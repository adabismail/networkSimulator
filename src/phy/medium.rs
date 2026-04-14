use crate::sim::event::{DevId, PortId};
use crate::sim::time::Time;

// A shared segment: every station hears every other one. Built either from a
// group of hubs or from a single half-duplex cable.
pub struct Station {
    pub dev: DevId,
    pub port: PortId,
    pub link: usize,
    pub prop: Time,
    pub hub: Option<(DevId, PortId)>,
}

pub struct Signal {
    pub id: u64,
    pub from: usize,
    // times are as seen at the centre of the segment (the hub)
    pub start: Time,
    pub end: Time,
    pub bytes: Vec<u8>,
    pub collided: bool,
    pub notified: bool,
}

#[derive(Default)]
pub struct Medium {
    pub stations: Vec<Station>,
    pub hub_ports: Vec<(DevId, Vec<PortId>)>,
    pub active: Vec<Signal>,
    pub jam: (Time, Time),
}

impl Medium {
    fn max_prop(&self) -> Time {
        self.stations.iter().map(|s| s.prop).max().unwrap_or(0)
    }

    pub fn prune(&mut self, now: Time) {
        let slack = self.max_prop();
        self.active.retain(|s| s.end + slack >= now);
    }

    pub fn busy_until(&self, station: usize, now: Time) -> Option<Time> {
        let p = self.stations[station].prop;
        let mut until: Option<Time> = None;
        for s in self.active.iter().filter(|s| s.from != station) {
            if now >= s.start + p && now < s.end + p {
                until = Some(until.map_or(s.end + p, |u| u.max(s.end + p)));
            }
        }
        let (from, to) = (self.jam.0 + p, self.jam.1 + p);
        if now >= from && now < to {
            until = Some(until.map_or(to, |u| u.max(to)));
        }
        until
    }
}
