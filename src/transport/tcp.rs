// A small TCP: three-way handshake, a sliding window (Go-Back-N, Selective
// Repeat or Stop-and-Wait, picked by the client and announced in the SYN) and
// a FIN exchange. Sequence numbers count segments rather than bytes, and the
// logs show them relative to the ISN the way Wireshark does.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddrV4};

use super::ports::{self, PortTable};
use crate::app::Notice;
use crate::arq::{take_once, Mode, Out, Receiver, Sender, Verdict};
use crate::net::ipv4::{pseudo_checksum, Ipv4Packet, PROTO_TCP};
use crate::sim::ctx::Ctx;
use crate::sim::event::Timer;
use crate::sim::time::{Time, MS};

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;

const OPT_MSS: u8 = 2;
const OPT_ARQ: u8 = 253;
const CONTROL: u32 = u32::MAX;
const MAX_TRIES: u32 = 6;

#[derive(Clone, Debug)]
pub struct Segment {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
    pub arq: Option<Mode>,
    pub payload: Vec<u8>,
}

impl Segment {
    pub fn encode(&self, src: Ipv4Addr, dst: Ipv4Addr) -> Vec<u8> {
        let mut opts = Vec::new();
        if let Some(mss) = self.mss {
            opts.extend_from_slice(&[OPT_MSS, 4]);
            opts.extend_from_slice(&mss.to_be_bytes());
        }
        if let Some(mode) = self.arq {
            opts.extend_from_slice(&[OPT_ARQ, 3, mode.code()]);
        }
        while opts.len() % 4 != 0 {
            opts.push(0);
        }
        let hlen = 20 + opts.len();
        let mut b = Vec::with_capacity(hlen + self.payload.len());
        b.extend_from_slice(&self.src_port.to_be_bytes());
        b.extend_from_slice(&self.dst_port.to_be_bytes());
        b.extend_from_slice(&self.seq.to_be_bytes());
        b.extend_from_slice(&self.ack.to_be_bytes());
        b.push(((hlen / 4) as u8) << 4);
        b.push(self.flags);
        b.extend_from_slice(&self.window.to_be_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]);
        b.extend_from_slice(&opts);
        b.extend_from_slice(&self.payload);
        let sum = pseudo_checksum(src, dst, PROTO_TCP, &b);
        b[16..18].copy_from_slice(&sum.to_be_bytes());
        b
    }

    pub fn decode(src: Ipv4Addr, dst: Ipv4Addr, b: &[u8]) -> Result<Segment, String> {
        if b.len() < 20 {
            return Err("truncated header".into());
        }
        if pseudo_checksum(src, dst, PROTO_TCP, b) != 0 {
            return Err("checksum mismatch".into());
        }
        let hlen = (b[12] >> 4) as usize * 4;
        if hlen < 20 || hlen > b.len() {
            return Err("bad data offset".into());
        }
        let (mut mss, mut arq) = (None, None);
        let mut i = 20;
        while i < hlen {
            match b[i] {
                0 => break,
                1 => i += 1,
                kind => {
                    let len = *b.get(i + 1).unwrap_or(&0) as usize;
                    if len < 2 || i + len > hlen {
                        break;
                    }
                    match kind {
                        OPT_MSS if len == 4 => mss = Some(u16::from_be_bytes([b[i + 2], b[i + 3]])),
                        OPT_ARQ if len == 3 => arq = Mode::from_code(b[i + 2]),
                        _ => {}
                    }
                    i += len;
                }
            }
        }
        Ok(Segment {
            src_port: u16::from_be_bytes([b[0], b[1]]),
            dst_port: u16::from_be_bytes([b[2], b[3]]),
            seq: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            ack: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            flags: b[13],
            window: u16::from_be_bytes([b[14], b[15]]),
            mss,
            arq,
            payload: b[hlen..].to_vec(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct ConnOpts {
    pub mode: Mode,
    pub window: u32,
    pub mss: usize,
    pub rto: Time,
    pub lose: Vec<u32>,
    pub lose_in: Vec<u32>,
}

impl Default for ConnOpts {
    fn default() -> Self {
        ConnOpts { mode: Mode::GoBackN, window: 4, mss: 64, rto: 40 * MS, lose: Vec::new(), lose_in: Vec::new() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    SynSent,
    SynReceived,
    Established,
    FinWait,
    Closed,
}

struct Conn {
    app: usize,
    local: SocketAddrV4,
    remote: SocketAddrV4,
    state: State,
    opts: ConnOpts,
    isn: u32,
    peer_isn: u32,
    tx: Sender,
    rx: Receiver,
    gens: HashMap<u32, u64>,
    closing: bool,
    tries: u32,
    ephemeral: bool,
}

impl Conn {
    fn wire(&self, rel: u32) -> u32 {
        self.isn.wrapping_add(1).wrapping_add(rel)
    }

    fn peer_wire(&self, rel: u32) -> u32 {
        self.peer_isn.wrapping_add(1).wrapping_add(rel)
    }

    fn peer_rel(&self, wire: u32) -> u32 {
        wire.wrapping_sub(self.peer_isn.wrapping_add(1))
    }

    fn tag(&self) -> String {
        format!("{}>{}", self.local.port(), self.remote)
    }
}

#[derive(Default)]
pub struct Io {
    pub packets: Vec<(Ipv4Packet, bool)>,
    pub notes: VecDeque<(usize, usize, Notice)>,
}

#[derive(Default)]
pub struct Tcp {
    conns: Vec<Conn>,
    listeners: HashMap<u16, usize>,
    ports: PortTable,
}

impl Tcp {
    pub fn listen(&mut self, port: u16, app: usize) -> Result<(), String> {
        if !self.ports.bind(port) {
            return Err(format!("tcp/{port} is already taken"));
        }
        self.listeners.insert(port, app);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        &mut self,
        me: &str,
        ip: Ipv4Addr,
        remote: SocketAddrV4,
        app: usize,
        opts: ConnOpts,
        ctx: &mut Ctx,
        io: &mut Io,
    ) {
        let port = self.ports.ephemeral();
        let isn = ctx.rng.next() as u32;
        log!(
            Tcp,
            me,
            "process bound to ephemeral port {port}, connecting to {remote} ({})",
            ports::describe(remote.port())
        );
        let conn = Conn {
            app,
            local: SocketAddrV4::new(ip, port),
            remote,
            state: State::SynSent,
            tx: Sender::new(opts.mode, opts.window),
            rx: Receiver::new(opts.mode, opts.window),
            opts,
            isn,
            peer_isn: 0,
            gens: HashMap::new(),
            closing: false,
            tries: 1,
            ephemeral: true,
        };
        log!(
            Tcp,
            me,
            "{} SYN seq={isn} window={} mss={} arq={}",
            conn.tag(),
            conn.opts.window,
            conn.opts.mss,
            conn.opts.mode.label()
        );
        self.conns.push(conn);
        let id = self.conns.len() - 1;
        self.control(id, SYN, isn, 0, io);
        self.arm(id, CONTROL, ctx);
    }

    pub fn send(&mut self, me: &str, id: usize, data: &[u8], ctx: &mut Ctx, io: &mut Io) {
        let c = &mut self.conns[id];
        if c.state == State::Closed || c.closing {
            return;
        }
        for chunk in data.chunks(c.opts.mss.max(1)) {
            c.tx.push(chunk.to_vec());
        }
        if c.state == State::Established {
            self.pump(me, id, ctx, io);
        }
    }

    pub fn close(&mut self, me: &str, id: usize, ctx: &mut Ctx, io: &mut Io) {
        if self.conns[id].state == State::Closed {
            return;
        }
        self.conns[id].closing = true;
        self.maybe_fin(me, id, ctx, io);
    }

    pub fn input(&mut self, me: &str, pkt: &Ipv4Packet, ctx: &mut Ctx, io: &mut Io) {
        let seg = match Segment::decode(pkt.src, pkt.dst, &pkt.payload) {
            Ok(s) => s,
            Err(e) => {
                log!(Tcp, me, "segment from {} dropped: {e}", pkt.src);
                return;
            }
        };
        let remote = SocketAddrV4::new(pkt.src, seg.src_port);
        match self.conns.iter().position(|c| c.local.port() == seg.dst_port && c.remote == remote) {
            Some(id) => self.handle(me, id, seg, ctx, io),
            None => self.accept(me, pkt.dst, remote, seg, ctx, io),
        }
    }

    pub fn timer(&mut self, me: &str, id: usize, key: u32, gen: u64, ctx: &mut Ctx, io: &mut Io) {
        let Some(c) = self.conns.get_mut(id) else { return };
        if c.gens.get(&key) != Some(&gen) || c.state == State::Closed {
            return;
        }
        if key == CONTROL {
            c.tries += 1;
            if c.tries > MAX_TRIES {
                log!(Tcp, me, "{} no answer after {MAX_TRIES} tries, giving up", c.tag());
                c.state = State::Closed;
                let app = c.app;
                self.release(id);
                io.notes.push_back((app, id, Notice::Failed));
                return;
            }
            let (state, isn, tag) = (c.state, c.isn, c.tag());
            match state {
                State::SynSent => {
                    log!(Tcp, me, "{tag} SYN not answered, sending it again");
                    self.control(id, SYN, isn, 0, io);
                }
                State::SynReceived => {
                    log!(Tcp, me, "{tag} SYN+ACK not answered, sending it again");
                    let ack = self.conns[id].peer_isn.wrapping_add(1);
                    self.control(id, SYN | ACK, isn, ack, io);
                }
                State::FinWait => {
                    log!(Tcp, me, "{tag} FIN not answered, sending it again");
                    let seq = self.conns[id].wire(self.conns[id].tx.end());
                    self.control(id, FIN, seq, 0, io);
                }
                _ => return,
            }
            self.arm(id, CONTROL, ctx);
            return;
        }
        let (base, next, mode, tag) = (c.tx.base(), c.tx.next(), c.tx.mode(), c.tag());
        let mut outs = Vec::new();
        if c.tx.on_timeout(key, &mut outs) {
            match mode {
                Mode::SelectiveRepeat => log!(Tcp, me, "{tag} timeout on seq {key}, resending only that segment"),
                Mode::GoBackN => {
                    log!(Tcp, me, "{tag} timeout, going back to seq {base}, resending {base}..{}", next - 1)
                }
                Mode::StopAndWait => log!(Tcp, me, "{tag} timeout, resending seq {base}"),
            }
        }
        self.apply(me, id, outs, ctx, io);
    }

    fn accept(&mut self, me: &str, local_ip: Ipv4Addr, remote: SocketAddrV4, seg: Segment, ctx: &mut Ctx, io: &mut Io) {
        if seg.flags & RST != 0 {
            return;
        }
        let listener = self.listeners.get(&seg.dst_port).copied();
        let app = match listener {
            Some(app) if seg.flags & SYN != 0 && seg.flags & ACK == 0 => app,
            _ => {
                log!(Tcp, me, "nothing listening on tcp/{}, answering {remote} with RST", seg.dst_port);
                let rst = Segment {
                    src_port: seg.dst_port,
                    dst_port: seg.src_port,
                    seq: seg.ack,
                    ack: seg.seq.wrapping_add(1),
                    flags: RST | ACK,
                    window: 0,
                    mss: None,
                    arq: None,
                    payload: Vec::new(),
                };
                let bytes = rst.encode(local_ip, *remote.ip());
                io.packets.push((Ipv4Packet::new(local_ip, *remote.ip(), PROTO_TCP, bytes), false));
                return;
            }
        };
        let defaults = ConnOpts::default();
        let opts = ConnOpts {
            mode: seg.arq.unwrap_or(Mode::GoBackN),
            window: (seg.window as u32).max(1),
            mss: seg.mss.map(|m| m as usize).unwrap_or(defaults.mss),
            ..defaults
        };
        let isn = ctx.rng.next() as u32;
        let conn = Conn {
            app,
            local: SocketAddrV4::new(local_ip, seg.dst_port),
            remote,
            state: State::SynReceived,
            tx: Sender::new(opts.mode, opts.window),
            rx: Receiver::new(opts.mode, opts.window),
            opts,
            isn,
            peer_isn: seg.seq,
            gens: HashMap::new(),
            closing: false,
            tries: 1,
            ephemeral: false,
        };
        log!(
            Tcp,
            me,
            "{} SYN from {remote} for {} ({}), agreeing on {} window {} -> SYN+ACK seq={isn}",
            conn.tag(),
            seg.dst_port,
            ports::describe(seg.dst_port),
            conn.opts.mode.label(),
            conn.opts.window
        );
        self.conns.push(conn);
        let id = self.conns.len() - 1;
        self.control(id, SYN | ACK, isn, seg.seq.wrapping_add(1), io);
        self.arm(id, CONTROL, ctx);
    }

    fn handle(&mut self, me: &str, id: usize, seg: Segment, ctx: &mut Ctx, io: &mut Io) {
        let (state, app, tag) = (self.conns[id].state, self.conns[id].app, self.conns[id].tag());

        if seg.flags & RST != 0 {
            if state != State::Closed {
                log!(Tcp, me, "{tag} connection refused/reset by peer");
                self.conns[id].state = State::Closed;
                self.release(id);
                io.notes.push_back((app, id, Notice::Failed));
            }
            return;
        }

        if seg.flags & SYN != 0 {
            let c = &self.conns[id];
            let (isn, peer_ack) = (c.isn, c.peer_isn.wrapping_add(1));
            match state {
                State::SynSent if seg.flags & ACK != 0 && seg.ack == isn.wrapping_add(1) => {
                    let c = &mut self.conns[id];
                    c.peer_isn = seg.seq;
                    c.state = State::Established;
                    let w = c.opts.window.min(seg.window as u32).max(1);
                    c.tx.set_window(w);
                    if let Some(m) = seg.mss {
                        c.opts.mss = c.opts.mss.min(m as usize);
                    }
                    log!(Tcp, me, "{tag} SYN+ACK seq={} received, ACK sent, connection established", seg.seq);
                    let (seq, ack) = (c.wire(0), seg.seq.wrapping_add(1));
                    self.control(id, ACK, seq, ack, io);
                    self.disarm(id, CONTROL);
                    io.notes.push_back((app, id, Notice::Connected));
                    self.pump(me, id, ctx, io);
                }
                State::SynReceived => self.control(id, SYN | ACK, isn, peer_ack, io),
                State::Established | State::FinWait => {
                    let seq = self.conns[id].wire(0);
                    self.control(id, ACK, seq, seg.seq.wrapping_add(1), io);
                }
                _ => {}
            }
            return;
        }

        if state == State::SynReceived {
            let handshake_ack = seg.flags & ACK != 0 && seg.ack == self.conns[id].isn.wrapping_add(1);
            if handshake_ack || !seg.payload.is_empty() {
                self.conns[id].state = State::Established;
                self.disarm(id, CONTROL);
                log!(Tcp, me, "{tag} handshake complete, connection established");
                io.notes.push_back((app, id, Notice::Connected));
            }
            if seg.payload.is_empty() && seg.flags & FIN == 0 {
                return;
            }
        }

        if seg.flags & FIN != 0 {
            self.on_fin(me, id, &seg, io);
        } else if !seg.payload.is_empty() {
            self.on_data(me, id, seg, io);
        } else if seg.flags & ACK != 0 {
            self.on_ack(me, id, seg.ack, ctx, io);
        }
    }

    fn on_data(&mut self, me: &str, id: usize, seg: Segment, io: &mut Io) {
        let c = &mut self.conns[id];
        if !matches!(c.state, State::Established | State::FinWait) {
            return;
        }
        let rel = c.peer_rel(seg.seq);
        let len = seg.payload.len();
        if take_once(&mut c.opts.lose_in, rel) {
            log!(Tcp, me, "{} seq={rel} len={len} lost in the network (simulated), never delivered", c.tag());
            return;
        }
        let expected = c.rx.expected();
        let rx = c.rx.on_data(rel, seg.payload);
        let what = match rx.verdict {
            Verdict::Accepted if rx.deliver.len() > 1 => {
                format!("in order, delivered with {} buffered after it", rx.deliver.len() - 1)
            }
            Verdict::Accepted => "in order, delivered".to_string(),
            Verdict::Buffered => format!("out of order, buffered until {expected} arrives"),
            Verdict::Duplicate => "duplicate".to_string(),
            Verdict::Discarded => format!("out of order (expected {expected}), discarded"),
        };
        let ack_txt = rx.ack.map(|a| format!(", ACK {a}")).unwrap_or_default();
        log!(Tcp, me, "{} got seq={rel} len={len}: {what}{ack_txt}", c.tag());
        let app = c.app;
        for d in rx.deliver {
            io.notes.push_back((app, id, Notice::Data(d)));
        }
        if let Some(a) = rx.ack {
            let c = &self.conns[id];
            let (seq, ack) = (c.wire(c.tx.next()), c.peer_wire(a));
            self.control(id, ACK, seq, ack, io);
        }
    }

    fn on_ack(&mut self, me: &str, id: usize, wire_ack: u32, ctx: &mut Ctx, io: &mut Io) {
        let c = &mut self.conns[id];
        if !matches!(c.state, State::Established | State::FinWait) {
            return;
        }
        let rel = wire_ack.wrapping_sub(c.isn.wrapping_add(1));
        let mut outs = Vec::new();
        if c.tx.on_ack(rel, &mut outs) {
            let base = c.tx.base();
            log!(Tcp, me, "{} ACK {rel} received, window now {}..{}", c.tag(), base, base + c.tx.window() - 1);
        } else if c.state == State::Established {
            log!(Tcp, me, "{} ACK {rel} ignored (old or duplicate)", c.tag());
        }
        self.apply(me, id, outs, ctx, io);
        self.maybe_fin(me, id, ctx, io);
    }

    fn on_fin(&mut self, me: &str, id: usize, seg: &Segment, io: &mut Io) {
        let c = &self.conns[id];
        let (state, app, tag) = (c.state, c.app, c.tag());
        let my_fin = c.wire(c.tx.end());
        let answer_ack = seg.seq.wrapping_add(1);

        if seg.flags & ACK != 0 {
            match state {
                State::FinWait => {
                    log!(Tcp, me, "{tag} FIN+ACK received, last ACK sent, connection closed");
                    self.conns[id].state = State::Closed;
                    self.control(id, ACK, my_fin.wrapping_add(1), answer_ack, io);
                    self.disarm(id, CONTROL);
                    self.release(id);
                    io.notes.push_back((app, id, Notice::Closed));
                }
                State::Closed => self.control(id, ACK, my_fin.wrapping_add(1), answer_ack, io),
                _ => {}
            }
            return;
        }

        match state {
            State::Established | State::FinWait => {
                let rel = c.peer_rel(seg.seq);
                if rel != c.rx.expected() {
                    log!(Tcp, me, "{tag} FIN came before all the data (still expecting {}), ignored", c.rx.expected());
                    return;
                }
                log!(Tcp, me, "{tag} FIN from peer, answering FIN+ACK, connection closed");
                self.conns[id].state = State::Closed;
                self.control(id, FIN | ACK, my_fin, answer_ack, io);
                for k in [CONTROL, 0] {
                    self.disarm(id, k);
                }
                self.release(id);
                io.notes.push_back((app, id, Notice::Closed));
            }
            State::Closed => self.control(id, FIN | ACK, my_fin, answer_ack, io),
            _ => {}
        }
    }

    fn maybe_fin(&mut self, me: &str, id: usize, ctx: &mut Ctx, io: &mut Io) {
        let c = &mut self.conns[id];
        if !c.closing || c.state != State::Established || !c.tx.idle() {
            return;
        }
        c.state = State::FinWait;
        c.tries = 1;
        let seq = c.wire(c.tx.end());
        log!(Tcp, me, "{} everything acknowledged, sending FIN", c.tag());
        self.control(id, FIN, seq, 0, io);
        self.arm(id, CONTROL, ctx);
    }

    fn pump(&mut self, me: &str, id: usize, ctx: &mut Ctx, io: &mut Io) {
        let mut outs = Vec::new();
        self.conns[id].tx.poll(&mut outs);
        self.apply(me, id, outs, ctx, io);
    }

    fn apply(&mut self, me: &str, id: usize, outs: Vec<Out>, ctx: &mut Ctx, io: &mut Io) {
        for out in outs {
            match out {
                Out::Send { seq, data, again } => {
                    let c = &mut self.conns[id];
                    let lost = !again && take_once(&mut c.opts.lose, seq);
                    let (base, w) = (c.tx.base(), c.tx.window());
                    log!(
                        Tcp,
                        me,
                        "{} {} seq={seq} len={} [window {}..{}]{}",
                        c.tag(),
                        if again { "RESEND" } else { "DATA" },
                        data.len(),
                        base,
                        base + w - 1,
                        if lost { " - this one will be lost on the way" } else { "" }
                    );
                    let wire = c.wire(seq);
                    let seg = self.segment(id, PSH, wire, 0, data);
                    self.emit(id, seg, lost, io);
                }
                Out::StartTimer(k) => self.arm(id, k, ctx),
                Out::StopTimer(k) => self.disarm(id, k),
            }
        }
    }

    fn segment(&self, id: usize, flags: u8, seq: u32, ack: u32, payload: Vec<u8>) -> Segment {
        let c = &self.conns[id];
        let syn = flags & SYN != 0;
        Segment {
            src_port: c.local.port(),
            dst_port: c.remote.port(),
            seq,
            ack,
            flags,
            window: c.opts.window as u16,
            mss: syn.then_some(c.opts.mss as u16),
            arq: syn.then_some(c.opts.mode),
            payload,
        }
    }

    fn control(&mut self, id: usize, flags: u8, seq: u32, ack: u32, io: &mut Io) {
        let seg = self.segment(id, flags, seq, ack, Vec::new());
        self.emit(id, seg, false, io);
    }

    fn emit(&self, id: usize, seg: Segment, lost: bool, io: &mut Io) {
        let c = &self.conns[id];
        let (src, dst) = (*c.local.ip(), *c.remote.ip());
        let bytes = seg.encode(src, dst);
        io.packets.push((Ipv4Packet::new(src, dst, PROTO_TCP, bytes), lost));
    }

    fn arm(&mut self, id: usize, key: u32, ctx: &mut Ctx) {
        let c = &mut self.conns[id];
        let g = c.gens.entry(key).or_insert(0);
        *g += 1;
        let gen = *g;
        ctx.after(c.opts.rto, Timer::Tcp { conn: id, key, gen });
    }

    fn disarm(&mut self, id: usize, key: u32) {
        *self.conns[id].gens.entry(key).or_insert(0) += 1;
    }

    fn release(&mut self, id: usize) {
        let c = &self.conns[id];
        if c.ephemeral {
            self.ports.release(c.local.port());
        }
    }
}
