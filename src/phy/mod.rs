mod link;
mod medium;

use std::collections::{HashMap, VecDeque};

pub use link::{fmt_rate, Link, LinkCfg};
use medium::{Medium, Signal, Station};

use crate::rng::Rng;
use crate::sim::event::{DevId, Event, PortId, Queue};
use crate::sim::time::{fmt_dur, Time};

const JAM_BITS: u64 = 32;
const IFG_BITS: u64 = 96;
const SLOT_BITS: u64 = 512;
const MAX_ATTEMPTS: u32 = 16;

#[derive(Debug)]
pub enum PhyEvent {
    Try { dev: DevId, port: PortId },
    TxEnd { dev: DevId, port: PortId, tx: u64 },
    Arrive { medium: usize, tx: u64 },
    Collision { dev: DevId, port: PortId, tx: u64 },
    Release { medium: usize, tx: u64 },
}

#[derive(Clone, Copy)]
enum Attach {
    P2p(usize),
    Shared { medium: usize, station: usize },
}

struct Port {
    attach: Attach,
    queue: VecDeque<Vec<u8>>,
    engaged: bool,
    current: Option<u64>,
    attempts: u32,
}

impl Port {
    fn new(attach: Attach) -> Port {
        Port { attach, queue: VecDeque::new(), engaged: false, current: None, attempts: 0 }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub frames: u64,
    pub bytes: u64,
    pub collisions: u64,
    pub corrupted: u64,
    pub dropped: u64,
}

impl Stats {
    pub fn render(&self) -> String {
        format!(
            "frames transmitted    {}\nbytes on the wire     {}\ncollisions            {}\nframes hit by noise   {}\nframes given up on    {}\n",
            self.frames, self.bytes, self.collisions, self.corrupted, self.dropped
        )
    }
}

pub struct Phy {
    pub links: Vec<Link>,
    ports: HashMap<(DevId, PortId), Port>,
    media: Vec<Medium>,
    names: Vec<String>,
    port_names: Vec<Vec<String>>,
    next_tx: u64,
    pub stats: Stats,
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

impl Phy {
    pub fn new(names: Vec<String>, port_names: Vec<Vec<String>>, hubs: &[bool], links: Vec<Link>) -> Phy {
        let mut parent: Vec<usize> = (0..names.len()).collect();
        for l in &links {
            if hubs[l.a.0] && hubs[l.b.0] {
                let (ra, rb) = (find(&mut parent, l.a.0), find(&mut parent, l.b.0));
                parent[ra] = rb;
            }
        }

        let mut media: Vec<Medium> = Vec::new();
        let mut medium_of: HashMap<usize, usize> = HashMap::new();
        for d in (0..names.len()).filter(|&d| hubs[d]) {
            let root = find(&mut parent, d);
            let m = *medium_of.entry(root).or_insert_with(|| {
                media.push(Medium::default());
                media.len() - 1
            });
            media[m].hub_ports.push((d, Vec::new()));
        }

        let mut ports = HashMap::new();
        for (i, l) in links.iter().enumerate() {
            for end in [l.a, l.b] {
                if hubs[end.0] {
                    let m = medium_of[&find(&mut parent, end.0)];
                    if let Some(h) = media[m].hub_ports.iter_mut().find(|h| h.0 == end.0) {
                        h.1.push(end.1);
                    }
                }
            }
            match (hubs[l.a.0], hubs[l.b.0]) {
                (true, true) => {}
                (true, false) | (false, true) => {
                    let (hub, st) = if hubs[l.a.0] { (l.a, l.b) } else { (l.b, l.a) };
                    let m = medium_of[&find(&mut parent, hub.0)];
                    media[m].stations.push(Station {
                        dev: st.0,
                        port: st.1,
                        link: i,
                        prop: l.cfg.delay,
                        hub: Some(hub),
                    });
                    let station = media[m].stations.len() - 1;
                    ports.insert(st, Port::new(Attach::Shared { medium: m, station }));
                }
                (false, false) if l.cfg.half_duplex => {
                    let mut m = Medium::default();
                    for end in [l.a, l.b] {
                        let prop = (l.cfg.delay / 2).max(1);
                        m.stations.push(Station { dev: end.0, port: end.1, link: i, prop, hub: None });
                    }
                    media.push(m);
                    let medium = media.len() - 1;
                    ports.insert(l.a, Port::new(Attach::Shared { medium, station: 0 }));
                    ports.insert(l.b, Port::new(Attach::Shared { medium, station: 1 }));
                }
                (false, false) => {
                    ports.insert(l.a, Port::new(Attach::P2p(i)));
                    ports.insert(l.b, Port::new(Attach::P2p(i)));
                }
            }
        }
        Phy { links, ports, media, names, port_names, next_tx: 0, stats: Stats::default() }
    }

    pub fn is_shared(&self, dev: DevId, port: PortId) -> bool {
        matches!(self.ports.get(&(dev, port)).map(|p| p.attach), Some(Attach::Shared { .. }))
    }

    pub fn set_link(&mut self, a: DevId, b: DevId, up: bool) -> bool {
        let mut found = false;
        for l in self.links.iter_mut().filter(|l| (l.a.0 == a && l.b.0 == b) || (l.a.0 == b && l.b.0 == a)) {
            l.up = up;
            found = true;
        }
        found
    }

    pub fn send(&mut self, dev: DevId, port: PortId, bytes: Vec<u8>, now: Time, q: &mut Queue) {
        let Some(p) = self.ports.get_mut(&(dev, port)) else {
            log!(Phy, self.names[dev], "{}: no cable plugged in, frame lost", self.port_names[dev][port]);
            self.stats.dropped += 1;
            return;
        };
        p.queue.push_back(bytes);
        if !p.engaged {
            p.engaged = true;
            q.push(now, Event::Phy(PhyEvent::Try { dev, port }));
        }
    }

    pub fn handle(&mut self, ev: PhyEvent, now: Time, q: &mut Queue, rng: &mut Rng) {
        match ev {
            PhyEvent::Try { dev, port } => self.try_send(dev, port, now, q, rng),
            PhyEvent::TxEnd { dev, port, tx } => self.tx_end(dev, port, tx, now, q),
            PhyEvent::Arrive { medium, tx } => self.arrive(medium, tx, now, q),
            PhyEvent::Collision { dev, port, tx } => self.collision(dev, port, tx, now, q, rng),
            PhyEvent::Release { medium, tx } => self.release(medium, tx, now, q, rng),
        }
    }

    fn bit_time(&self, key: (DevId, PortId)) -> Time {
        match self.ports.get(&key).map(|p| p.attach) {
            Some(Attach::P2p(li)) => self.links[li].bit_time(),
            Some(Attach::Shared { medium, station }) => {
                self.links[self.media[medium].stations[station].link].bit_time()
            }
            None => 100,
        }
    }

    fn try_send(&mut self, dev: DevId, port: PortId, now: Time, q: &mut Queue, rng: &mut Rng) {
        let key = (dev, port);
        let (attach, frame) = match self.ports.get_mut(&key) {
            Some(p) => match p.queue.front() {
                Some(b) => (p.attach, b.clone()),
                None => {
                    p.engaged = false;
                    return;
                }
            },
            None => return,
        };
        let who = &self.names[dev];
        let lbl = &self.port_names[dev][port];
        let bits = frame.len() as u64 * 8;

        match attach {
            Attach::P2p(li) => {
                self.next_tx += 1;
                let tx = self.next_tx;
                let link = &self.links[li];
                let dur = link.tx_time(frame.len());
                let to = link.peer(key);
                let arrive = now + dur + link.cfg.delay;
                if link.up {
                    log!(
                        Phy,
                        who,
                        "{lbl}: {bits} bits onto the cable to {} ({} to serialize)",
                        self.names[to.0],
                        fmt_dur(dur)
                    );
                    self.deliver(li, to, frame, arrive, q, rng);
                } else {
                    log!(Phy, who, "{lbl}: link is down, the signal goes nowhere");
                }
                self.ports.get_mut(&key).unwrap().current = Some(tx);
                q.push(now + dur, Event::Phy(PhyEvent::TxEnd { dev, port, tx }));
            }
            Attach::Shared { medium, station } => {
                let m = &mut self.media[medium];
                m.prune(now);
                let link = &self.links[m.stations[station].link];
                let bit = link.bit_time();
                if let Some(until) = m.busy_until(station, now) {
                    log!(Phy, who, "{lbl}: carrier sensed, deferring");
                    q.push(until + IFG_BITS * bit, Event::Phy(PhyEvent::Try { dev, port }));
                    return;
                }
                let dur = link.tx_time(frame.len());
                let prop = m.stations[station].prop;
                self.next_tx += 1;
                let tx = self.next_tx;
                let p = self.ports.get_mut(&key).unwrap();
                let attempt = p.attempts + 1;
                p.current = Some(tx);
                m.active.push(Signal {
                    id: tx,
                    from: station,
                    start: now + prop,
                    end: now + dur + prop,
                    bytes: frame,
                    collided: false,
                    notified: false,
                });
                if attempt > 1 {
                    log!(Phy, who, "{lbl}: medium idle, transmitting {bits} bits (attempt {attempt})");
                } else {
                    log!(Phy, who, "{lbl}: medium idle, transmitting {bits} bits");
                }
                q.push(now + prop, Event::Phy(PhyEvent::Arrive { medium, tx }));
                q.push(now + dur, Event::Phy(PhyEvent::TxEnd { dev, port, tx }));
            }
        }
    }

    fn tx_end(&mut self, dev: DevId, port: PortId, tx: u64, now: Time, q: &mut Queue) {
        let key = (dev, port);
        let bit = self.bit_time(key);
        let Some(p) = self.ports.get_mut(&key) else { return };
        if p.current != Some(tx) {
            return;
        }
        p.current = None;
        p.attempts = 0;
        if let Some(sent) = p.queue.pop_front() {
            self.stats.frames += 1;
            self.stats.bytes += sent.len() as u64;
        }
        if p.queue.is_empty() {
            p.engaged = false;
        } else {
            q.push(now + IFG_BITS * bit, Event::Phy(PhyEvent::Try { dev, port }));
        }
        if matches!(p.attach, Attach::Shared { .. }) {
            log!(Phy, self.names[dev], "{}: frame out, no collision seen", self.port_names[dev][port]);
        }
    }

    fn arrive(&mut self, mi: usize, tx: u64, now: Time, q: &mut Queue) {
        let m = &mut self.media[mi];
        let Some(idx) = m.active.iter().position(|s| s.id == tx) else { return };
        if m.active[idx].collided {
            // already caught up in a collision reported by an earlier arrival
            let end = m.active[idx].end;
            q.push(end, Event::Phy(PhyEvent::Release { medium: mi, tx }));
            return;
        }
        let jammed = now >= m.jam.0 && now < m.jam.1;
        let clash: Vec<usize> = m
            .active
            .iter()
            .enumerate()
            .filter(|(i, s)| *i != idx && s.start <= now && now < s.end)
            .map(|(i, _)| i)
            .collect();
        let from = m.active[idx].from;
        let bit = self.links[m.stations[from].link].bit_time();

        if clash.is_empty() && !jammed {
            let input = m.stations[from].hub;
            for (hub, ports) in &m.hub_ports {
                let inp = input.filter(|h| h.0 == *hub).map(|h| h.1);
                let outs: Vec<String> = ports.iter().filter(|p| Some(**p) != inp).map(|p| p.to_string()).collect();
                match inp {
                    Some(i) => {
                        log!(Phy, self.names[*hub], "bits on port{i}, regenerated out of ports {}", outs.join(","))
                    }
                    None => {
                        log!(Phy, self.names[*hub], "bits from the uplink, regenerated out of ports {}", outs.join(","))
                    }
                }
            }
        } else {
            self.stats.collisions += 1;
            m.jam = (now, m.jam.1.max(now + JAM_BITS * bit));
            let mut hit = clash;
            hit.push(idx);
            let mut parties = Vec::new();
            for i in hit {
                let s = &mut m.active[i];
                s.collided = true;
                let st = &m.stations[s.from];
                parties.push(format!("{}:{}", self.names[st.dev], self.port_names[st.dev][st.port]));
                if !s.notified {
                    s.notified = true;
                    q.push(now + st.prop, Event::Phy(PhyEvent::Collision { dev: st.dev, port: st.port, tx: s.id }));
                }
            }
            let place = m.hub_ports.first().map(|h| self.names[h.0].as_str()).unwrap_or("cable");
            log!(Phy, place, "COLLISION between {}, segment jammed", parties.join(" and "));
        }
        let end = m.active[idx].end;
        q.push(end, Event::Phy(PhyEvent::Release { medium: mi, tx }));
    }

    fn collision(&mut self, dev: DevId, port: PortId, tx: u64, now: Time, q: &mut Queue, rng: &mut Rng) {
        let key = (dev, port);
        let Some(p) = self.ports.get_mut(&key) else { return };
        if p.current != Some(tx) {
            return;
        }
        let Attach::Shared { medium, station } = p.attach else { return };
        let st = &self.media[medium].stations[station];
        let bit = self.links[st.link].bit_time();
        let prop = st.prop;
        let jam = JAM_BITS * bit;
        if let Some(s) = self.media[medium].active.iter_mut().find(|s| s.id == tx) {
            s.end = s.end.min(now + jam + prop);
        }
        p.current = None;
        p.attempts += 1;
        let who = &self.names[dev];
        let lbl = &self.port_names[dev][port];
        log!(Phy, who, "{lbl}: collision detected, stopping and sending a {JAM_BITS}-bit jam");
        if p.attempts >= MAX_ATTEMPTS {
            log!(Phy, who, "{lbl}: {MAX_ATTEMPTS} attempts failed, frame discarded");
            p.queue.pop_front();
            p.attempts = 0;
            self.stats.dropped += 1;
            if p.queue.is_empty() {
                p.engaged = false;
            } else {
                q.push(now + jam, Event::Phy(PhyEvent::Try { dev, port }));
            }
            return;
        }
        let k = p.attempts.min(10);
        let slots = rng.below(1 << k);
        let wait = slots * SLOT_BITS * bit;
        log!(Phy, who, "{lbl}: backoff k={k}, waiting {slots} of 0..{} slots ({})", (1u64 << k) - 1, fmt_dur(wait));
        q.push(now + jam + wait, Event::Phy(PhyEvent::Try { dev, port }));
    }

    fn release(&mut self, mi: usize, tx: u64, now: Time, q: &mut Queue, rng: &mut Rng) {
        let m = &self.media[mi];
        let Some(s) = m.active.iter().find(|s| s.id == tx) else { return };
        if s.collided {
            return;
        }
        let bytes = s.bytes.clone();
        let targets: Vec<(usize, (DevId, PortId), Time)> = m
            .stations
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != s.from)
            .map(|(_, st)| (st.link, (st.dev, st.port), st.prop))
            .collect();
        for (li, to, prop) in targets {
            self.deliver(li, to, bytes.clone(), now + prop, q, rng);
        }
    }

    fn deliver(&mut self, li: usize, to: (DevId, PortId), mut bytes: Vec<u8>, at: Time, q: &mut Queue, rng: &mut Rng) {
        let link = &mut self.links[li];
        if link.hit_by_noise(rng) {
            let n = link.frames;
            let pos = rng.below(bytes.len() as u64 * 8) as usize;
            bytes[pos / 8] ^= 1 << (pos % 8);
            self.stats.corrupted += 1;
            log!(
                Phy,
                self.names[to.0],
                "{}: noise on the line flips bit {pos} of incoming frame #{n}",
                self.port_names[to.0][to.1]
            );
        }
        q.push(at, Event::Frame { dev: to.0, port: to.1, bytes });
    }
}
