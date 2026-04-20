// Reliable link-layer transfer between two MAC addresses, carried in frames
// with ethertype 0x88b6. Used to show the flow control protocols on their own,
// without any IP underneath.

use std::collections::HashMap;

use super::mac::MacAddr;
use crate::arq::{take_once, Mode, Out, Receiver, Sender, Verdict};
use crate::sim::ctx::Ctx;
use crate::sim::event::Timer;
use crate::sim::time::{fmt_dur, Time, MS};

const DATA: u8 = 0;
const ACK: u8 = 1;
const HEADER: usize = 10;
const TIMEOUT: Time = 5 * MS;

pub type Outgoing = Vec<(MacAddr, Vec<u8>, bool)>;

struct Pdu {
    kind: u8,
    mode: Mode,
    window: u8,
    sid: u8,
    seq: u32,
    data: Vec<u8>,
}

impl Pdu {
    fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.kind, self.mode.code(), self.window, self.sid];
        b.extend_from_slice(&self.seq.to_be_bytes());
        b.extend_from_slice(&(self.data.len() as u16).to_be_bytes());
        b.extend_from_slice(&self.data);
        b
    }

    fn decode(b: &[u8]) -> Option<Pdu> {
        if b.len() < HEADER {
            return None;
        }
        let len = u16::from_be_bytes([b[8], b[9]]) as usize;
        Some(Pdu {
            kind: b[0],
            mode: Mode::from_code(b[1])?,
            window: b[2],
            sid: b[3],
            seq: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            data: b.get(HEADER..HEADER + len)?.to_vec(),
        })
    }
}

struct Outbound {
    peer: MacAddr,
    tx: Sender,
    gens: HashMap<u32, u64>,
    lose: Vec<u32>,
    total: u32,
    started: Time,
    done: bool,
}

struct Inbound {
    peer: MacAddr,
    sid: u8,
    rx: Receiver,
}

#[derive(Default)]
pub struct Llc {
    outbound: Vec<Outbound>,
    inbound: Vec<Inbound>,
}

impl Llc {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        me: &str,
        peer: MacAddr,
        mode: Mode,
        window: u32,
        frames: u32,
        size: usize,
        lose: Vec<u32>,
        ctx: &mut Ctx,
    ) -> Outgoing {
        let mut tx = Sender::new(mode, window.min(255));
        for k in 0..frames {
            tx.push(filler(me, k, size));
        }
        let sid = self.outbound.len();
        log!(Arq, me, "{} transfer #{sid} to {peer}: {frames} frames, window {}", mode.label(), tx.window());
        self.outbound.push(Outbound {
            peer,
            tx,
            gens: HashMap::new(),
            lose,
            total: frames,
            started: ctx.now,
            done: false,
        });
        let mut outs = Vec::new();
        self.outbound[sid].tx.poll(&mut outs);
        self.apply(me, sid, outs, ctx)
    }

    fn apply(&mut self, me: &str, sid: usize, outs: Vec<Out>, ctx: &mut Ctx) -> Outgoing {
        let s = &mut self.outbound[sid];
        let mut frames = Vec::new();
        for o in outs {
            match o {
                Out::Send { seq, data, again } => {
                    let lost = !again && take_once(&mut s.lose, seq);
                    let (base, w) = (s.tx.base(), s.tx.window());
                    log!(
                        Arq,
                        me,
                        "{} frame {seq} [window {}..{}]{}",
                        if again { "resend" } else { "send" },
                        base,
                        base + w - 1,
                        if lost { " - noise will corrupt this one" } else { "" }
                    );
                    let pdu = Pdu { kind: DATA, mode: s.tx.mode(), window: w as u8, sid: sid as u8, seq, data };
                    frames.push((s.peer, pdu.encode(), lost));
                }
                Out::StartTimer(k) => {
                    let g = s.gens.entry(k).or_insert(0);
                    *g += 1;
                    ctx.after(TIMEOUT, Timer::Arq { session: sid, key: k, gen: *g });
                }
                Out::StopTimer(k) => *s.gens.entry(k).or_insert(0) += 1,
            }
        }
        frames
    }

    pub fn input(&mut self, me: &str, from: MacAddr, payload: &[u8], ctx: &mut Ctx) -> Outgoing {
        let Some(pdu) = Pdu::decode(payload) else {
            log!(Arq, me, "malformed ARQ frame from {from}");
            return Vec::new();
        };
        if pdu.kind == ACK {
            return self.on_ack(me, from, pdu, ctx);
        }
        let idx = match self.inbound.iter().position(|i| i.peer == from && i.sid == pdu.sid) {
            Some(i) => i,
            None => {
                self.inbound.push(Inbound { peer: from, sid: pdu.sid, rx: Receiver::new(pdu.mode, pdu.window as u32) });
                self.inbound.len() - 1
            }
        };
        let inb = &mut self.inbound[idx];
        let expected = inb.rx.expected();
        let rx = inb.rx.on_data(pdu.seq, pdu.data);
        let what = match rx.verdict {
            Verdict::Accepted if rx.deliver.len() > 1 => {
                format!("in order, accepted with {} buffered after it", rx.deliver.len() - 1)
            }
            Verdict::Accepted => "in order, accepted".to_string(),
            Verdict::Buffered => format!("buffered, still missing {expected}"),
            Verdict::Duplicate => "duplicate".to_string(),
            Verdict::Discarded => format!("out of order (expected {expected}), discarded"),
        };
        let ack = rx.ack.map(|a| format!(", sending ACK {a}")).unwrap_or_default();
        log!(Arq, me, "frame {} from {from}: {what}{ack}", pdu.seq);
        for d in &rx.deliver {
            log!(Arq, me, "passed up: \"{}\"", String::from_utf8_lossy(d).trim_end());
        }
        match rx.ack {
            Some(a) => {
                let reply =
                    Pdu { kind: ACK, mode: pdu.mode, window: pdu.window, sid: pdu.sid, seq: a, data: Vec::new() };
                vec![(from, reply.encode(), false)]
            }
            None => Vec::new(),
        }
    }

    fn on_ack(&mut self, me: &str, from: MacAddr, pdu: Pdu, ctx: &mut Ctx) -> Outgoing {
        let sid = pdu.sid as usize;
        let Some(s) = self.outbound.get_mut(sid).filter(|s| s.peer == from) else { return Vec::new() };
        if s.done {
            return Vec::new();
        }
        let mut outs = Vec::new();
        if s.tx.on_ack(pdu.seq, &mut outs) {
            let base = s.tx.base();
            log!(Arq, me, "ACK {} from {from}, window slides to {}..{}", pdu.seq, base, base + s.tx.window() - 1);
        } else {
            log!(Arq, me, "ACK {} from {from} changes nothing", pdu.seq);
        }
        if s.tx.idle() {
            s.done = true;
            log!(
                Arq,
                me,
                "transfer #{sid} complete: {} frames acknowledged in {}, {} retransmission(s)",
                s.total,
                fmt_dur(ctx.now - s.started),
                s.tx.retransmits
            );
        }
        self.apply(me, sid, outs, ctx)
    }

    pub fn timer(&mut self, me: &str, sid: usize, key: u32, gen: u64, ctx: &mut Ctx) -> Outgoing {
        let Some(s) = self.outbound.get_mut(sid) else { return Vec::new() };
        if s.done || s.gens.get(&key) != Some(&gen) {
            return Vec::new();
        }
        let (base, next) = (s.tx.base(), s.tx.next());
        let mut outs = Vec::new();
        if !s.tx.on_timeout(key, &mut outs) {
            return Vec::new();
        }
        match s.tx.mode() {
            Mode::SelectiveRepeat => log!(Arq, me, "timer for frame {key} ran out, resending only that frame"),
            Mode::GoBackN => {
                log!(Arq, me, "timer ran out, going back to frame {base} and resending {base}..{}", next - 1)
            }
            Mode::StopAndWait => log!(Arq, me, "no ACK for frame {base} in time, sending it again"),
        }
        self.apply(me, sid, outs, ctx)
    }
}

fn filler(me: &str, k: u32, size: usize) -> Vec<u8> {
    let mut s = format!("{me} frame {k:02}");
    while s.len() < size {
        s.push(' ');
    }
    s.into_bytes()
}
