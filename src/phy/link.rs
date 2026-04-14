use crate::rng::Rng;
use crate::sim::event::{DevId, PortId};
use crate::sim::time::{Time, US};

#[derive(Clone, Debug)]
pub struct LinkCfg {
    pub delay: Time,
    pub bandwidth: u64,
    pub half_duplex: bool,
    pub drop: Vec<u64>,
    pub loss: f64,
}

impl Default for LinkCfg {
    fn default() -> Self {
        LinkCfg { delay: 2 * US, bandwidth: 10_000_000, half_duplex: false, drop: Vec::new(), loss: 0.0 }
    }
}

pub struct Link {
    pub a: (DevId, PortId),
    pub b: (DevId, PortId),
    pub cfg: LinkCfg,
    pub up: bool,
    pub frames: u64,
}

impl Link {
    pub fn new(a: (DevId, PortId), b: (DevId, PortId), cfg: LinkCfg) -> Link {
        Link { a, b, cfg, up: true, frames: 0 }
    }

    pub fn peer(&self, end: (DevId, PortId)) -> (DevId, PortId) {
        if end == self.a {
            self.b
        } else {
            self.a
        }
    }

    pub fn bit_time(&self) -> Time {
        (1_000_000_000 / self.cfg.bandwidth).max(1)
    }

    pub fn tx_time(&self, bytes: usize) -> Time {
        bytes as u64 * 8 * 1_000_000_000 / self.cfg.bandwidth
    }

    pub fn hit_by_noise(&mut self, rng: &mut Rng) -> bool {
        self.frames += 1;
        self.cfg.drop.contains(&self.frames) || rng.chance(self.cfg.loss)
    }
}

pub fn fmt_rate(bps: u64) -> String {
    if bps >= 1_000_000_000 && bps.is_multiple_of(1_000_000_000) {
        format!("{} Gb/s", bps / 1_000_000_000)
    } else if bps >= 1_000_000 && bps.is_multiple_of(1_000_000) {
        format!("{} Mb/s", bps / 1_000_000)
    } else if bps >= 1_000 && bps.is_multiple_of(1_000) {
        format!("{} kb/s", bps / 1_000)
    } else {
        format!("{bps} b/s")
    }
}
