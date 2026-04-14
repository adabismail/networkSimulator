use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::net::Ipv4Addr;

use super::time::Time;
use crate::phy::PhyEvent;
use crate::scenario::Command;

pub type DevId = usize;
pub type PortId = usize;

#[derive(Clone, Copy, Debug)]
pub enum Timer {
    ArpRetry(Ipv4Addr),
    RipUpdate,
    RipTriggered,
    RipAge,
    Ping { dst: Ipv4Addr, ttl: u8, seq: u16, left: u16 },
    Arq { session: usize, key: u32, gen: u64 },
    Tcp { conn: usize, key: u32, gen: u64 },
}

pub enum Event {
    Phy(PhyEvent),
    Frame { dev: DevId, port: PortId, bytes: Vec<u8> },
    Timer { dev: DevId, timer: Timer },
    Cmd { line: usize, cmd: Command },
}

struct Entry {
    at: Time,
    seq: u64,
    ev: Event,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.seq == other.seq
    }
}

impl Eq for Entry {}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Entry {
    // reversed so the heap pops the earliest event, ties broken by insertion order
    fn cmp(&self, other: &Self) -> Ordering {
        (other.at, other.seq).cmp(&(self.at, self.seq))
    }
}

#[derive(Default)]
pub struct Queue {
    heap: BinaryHeap<Entry>,
    seq: u64,
}

impl Queue {
    pub fn push(&mut self, at: Time, ev: Event) {
        self.seq += 1;
        self.heap.push(Entry { at, seq: self.seq, ev });
    }

    pub fn pop(&mut self) -> Option<(Time, Event)> {
        self.heap.pop().map(|e| (e.at, e.ev))
    }
}
