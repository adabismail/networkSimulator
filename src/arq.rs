// Sliding-window ARQ shared by the data link layer and TCP. The engine only
// keeps the window state; whoever owns it turns the Out actions into frames,
// segments and timers.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    StopAndWait,
    GoBackN,
    SelectiveRepeat,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.to_ascii_lowercase().as_str() {
            "sw" | "saw" | "stopwait" | "stop-and-wait" => Some(Mode::StopAndWait),
            "gbn" | "gobackn" | "go-back-n" => Some(Mode::GoBackN),
            "sr" | "selective" | "selective-repeat" => Some(Mode::SelectiveRepeat),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Option<Mode> {
        match c {
            0 => Some(Mode::StopAndWait),
            1 => Some(Mode::GoBackN),
            2 => Some(Mode::SelectiveRepeat),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::StopAndWait => "Stop-and-Wait",
            Mode::GoBackN => "Go-Back-N",
            Mode::SelectiveRepeat => "Selective Repeat",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Out {
    Send { seq: u32, data: Vec<u8>, again: bool },
    StartTimer(u32),
    StopTimer(u32),
}

pub struct Sender {
    mode: Mode,
    window: u32,
    base: u32,
    next: u32,
    queue: VecDeque<Vec<u8>>,
    acked: BTreeSet<u32>,
    pub retransmits: u32,
}

impl Sender {
    pub fn new(mode: Mode, window: u32) -> Sender {
        let window = if mode == Mode::StopAndWait { 1 } else { window.max(1) };
        Sender { mode, window, base: 0, next: 0, queue: VecDeque::new(), acked: BTreeSet::new(), retransmits: 0 }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn base(&self) -> u32 {
        self.base
    }

    pub fn next(&self) -> u32 {
        self.next
    }

    pub fn window(&self) -> u32 {
        self.window
    }

    pub fn set_window(&mut self, w: u32) {
        if self.mode != Mode::StopAndWait {
            self.window = w.max(1);
        }
    }

    pub fn push(&mut self, data: Vec<u8>) {
        self.queue.push_back(data);
    }

    pub fn idle(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn end(&self) -> u32 {
        self.base + self.queue.len() as u32
    }

    fn get(&self, seq: u32) -> Vec<u8> {
        self.queue[(seq - self.base) as usize].clone()
    }

    pub fn poll(&mut self, out: &mut Vec<Out>) {
        while self.next < self.base + self.window && self.next < self.end() {
            let seq = self.next;
            match self.mode {
                Mode::SelectiveRepeat => out.push(Out::StartTimer(seq)),
                _ if seq == self.base => out.push(Out::StartTimer(0)),
                _ => {}
            }
            out.push(Out::Send { seq, data: self.get(seq), again: false });
            self.next += 1;
        }
    }

    // GBN and stop-and-wait ACKs are cumulative ("next one I expect"),
    // selective repeat acknowledges exactly one sequence number.
    pub fn on_ack(&mut self, ack: u32, out: &mut Vec<Out>) -> bool {
        match self.mode {
            Mode::SelectiveRepeat => {
                if ack < self.base || ack >= self.next || !self.acked.insert(ack) {
                    return false;
                }
                out.push(Out::StopTimer(ack));
                while self.acked.remove(&self.base) {
                    self.queue.pop_front();
                    self.base += 1;
                }
            }
            _ => {
                if ack <= self.base || ack > self.next {
                    return false;
                }
                for _ in self.base..ack {
                    self.queue.pop_front();
                }
                self.base = ack;
                out.push(if self.base == self.next { Out::StopTimer(0) } else { Out::StartTimer(0) });
            }
        }
        self.poll(out);
        true
    }

    pub fn on_timeout(&mut self, key: u32, out: &mut Vec<Out>) -> bool {
        match self.mode {
            Mode::SelectiveRepeat => {
                if key < self.base || key >= self.next || self.acked.contains(&key) {
                    return false;
                }
                out.push(Out::StartTimer(key));
                out.push(Out::Send { seq: key, data: self.get(key), again: true });
                self.retransmits += 1;
            }
            _ => {
                if self.base == self.next {
                    return false;
                }
                out.push(Out::StartTimer(0));
                for seq in self.base..self.next {
                    out.push(Out::Send { seq, data: self.get(seq), again: true });
                    self.retransmits += 1;
                }
            }
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Accepted,
    Buffered,
    Duplicate,
    Discarded,
}

pub struct Rx {
    pub verdict: Verdict,
    pub ack: Option<u32>,
    pub deliver: Vec<Vec<u8>>,
}

pub struct Receiver {
    mode: Mode,
    window: u32,
    base: u32,
    held: BTreeMap<u32, Vec<u8>>,
}

impl Receiver {
    pub fn new(mode: Mode, window: u32) -> Receiver {
        let window = if mode == Mode::SelectiveRepeat { window.max(1) } else { 1 };
        Receiver { mode, window, base: 0, held: BTreeMap::new() }
    }

    pub fn expected(&self) -> u32 {
        self.base
    }

    pub fn on_data(&mut self, seq: u32, data: Vec<u8>) -> Rx {
        let mut deliver = Vec::new();
        if self.mode != Mode::SelectiveRepeat {
            let verdict = if seq == self.base {
                self.base += 1;
                deliver.push(data);
                Verdict::Accepted
            } else if seq < self.base {
                Verdict::Duplicate
            } else {
                Verdict::Discarded
            };
            return Rx { verdict, ack: Some(self.base), deliver };
        }

        if seq < self.base {
            return Rx { verdict: Verdict::Duplicate, ack: Some(seq), deliver };
        }
        if seq >= self.base + self.window {
            return Rx { verdict: Verdict::Discarded, ack: None, deliver };
        }
        let dup = self.held.insert(seq, data).is_some();
        while let Some(d) = self.held.remove(&self.base) {
            deliver.push(d);
            self.base += 1;
        }
        let verdict = if dup {
            Verdict::Duplicate
        } else if deliver.is_empty() {
            Verdict::Buffered
        } else {
            Verdict::Accepted
        };
        Rx { verdict, ack: Some(seq), deliver }
    }
}

pub fn take_once(list: &mut Vec<u32>, seq: u32) -> bool {
    match list.iter().position(|&s| s == seq) {
        Some(i) => {
            list.remove(i);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sends(out: &[Out]) -> Vec<u32> {
        out.iter().filter_map(|o| if let Out::Send { seq, .. } = o { Some(*seq) } else { None }).collect()
    }

    #[test]
    fn go_back_n_resends_whole_window() {
        let mut tx = Sender::new(Mode::GoBackN, 4);
        for i in 0..6u8 {
            tx.push(vec![i]);
        }
        let mut out = Vec::new();
        tx.poll(&mut out);
        assert_eq!(sends(&out), vec![0, 1, 2, 3]);
        out.clear();
        assert!(tx.on_ack(2, &mut out));
        assert_eq!(sends(&out), vec![4, 5]);
        out.clear();
        tx.on_timeout(0, &mut out);
        assert_eq!(sends(&out), vec![2, 3, 4, 5]);
    }

    #[test]
    fn selective_repeat_resends_one() {
        let mut tx = Sender::new(Mode::SelectiveRepeat, 4);
        for i in 0..4u8 {
            tx.push(vec![i]);
        }
        let mut out = Vec::new();
        tx.poll(&mut out);
        out.clear();
        tx.on_ack(0, &mut out);
        tx.on_ack(2, &mut out);
        tx.on_ack(3, &mut out);
        out.clear();
        tx.on_timeout(1, &mut out);
        assert_eq!(sends(&out), vec![1]);
        assert!(tx.on_ack(1, &mut out));
        assert!(tx.idle());
    }

    #[test]
    fn receivers() {
        let mut gbn = Receiver::new(Mode::GoBackN, 4);
        assert_eq!(gbn.on_data(0, vec![0]).ack, Some(1));
        let r = gbn.on_data(2, vec![2]);
        assert_eq!((r.verdict, r.ack), (Verdict::Discarded, Some(1)));

        let mut sr = Receiver::new(Mode::SelectiveRepeat, 4);
        assert_eq!(sr.on_data(1, vec![1]).verdict, Verdict::Buffered);
        let r = sr.on_data(0, vec![0]);
        assert_eq!(r.deliver.len(), 2);
        assert_eq!(sr.expected(), 2);
    }
}
