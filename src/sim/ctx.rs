use super::event::{DevId, Event, PortId, Queue, Timer};
use super::time::Time;
use crate::rng::Rng;

// What a device gets to see of the world while it handles one event.
pub struct Ctx<'a> {
    pub now: Time,
    pub dev: DevId,
    pub rng: &'a mut Rng,
    queue: &'a mut Queue,
    pub out: Vec<(PortId, Vec<u8>)>,
}

impl<'a> Ctx<'a> {
    pub fn new(now: Time, dev: DevId, rng: &'a mut Rng, queue: &'a mut Queue) -> Ctx<'a> {
        Ctx { now, dev, rng, queue, out: Vec::new() }
    }

    pub fn send(&mut self, port: PortId, bytes: Vec<u8>) {
        self.out.push((port, bytes));
    }

    pub fn after(&mut self, delay: Time, timer: Timer) {
        self.queue.push(self.now + delay, Event::Timer { dev: self.dev, timer });
    }
}
