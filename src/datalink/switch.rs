use std::collections::HashMap;
use std::fmt::Write;

use super::frame::Frame;
use super::mac::MacAddr;
use crate::sim::ctx::Ctx;
use crate::sim::event::PortId;
use crate::sim::time::{Time, SEC};

const AGING: Time = 300 * SEC;

// A learning bridge. A switch is the same thing with more ports, so both
// devices share this code and only differ in name and default port count.
pub struct Switch {
    pub name: String,
    pub bridge: bool,
    ports: usize,
    linked: Vec<bool>,
    table: HashMap<MacAddr, (PortId, Time)>,
}

impl Switch {
    pub fn new(name: &str, ports: usize, bridge: bool) -> Switch {
        Switch { name: name.to_string(), bridge, ports, linked: vec![false; ports], table: HashMap::new() }
    }

    pub fn ports(&self) -> usize {
        self.ports
    }

    pub fn set_linked(&mut self, port: PortId) {
        self.linked[port] = true;
    }

    pub fn on_frame(&mut self, port: PortId, bytes: Vec<u8>, ctx: &mut Ctx) {
        let frame = match Frame::decode(&bytes) {
            Ok(f) => f,
            Err(e) => {
                log!(Mac, self.name, "port{port}: {e}, frame dropped");
                return;
            }
        };
        let now = ctx.now;
        self.table.retain(|_, e| now - e.1 < AGING);

        if !frame.src.is_multicast() {
            match self.table.insert(frame.src, (port, now)) {
                None => log!(Mac, self.name, "learned {} is on port{port}", frame.src),
                Some((old, _)) if old != port => {
                    log!(Mac, self.name, "{} moved from port{old} to port{port}", frame.src)
                }
                _ => {}
            }
        }

        let known = if frame.dst.is_multicast() { None } else { self.table.get(&frame.dst).map(|e| e.0) };
        match known {
            Some(out) if out == port => {
                log!(Mac, self.name, "{} -> {} is on the same port{port}, filtered", frame.src, frame.dst);
            }
            Some(out) => {
                log!(Mac, self.name, "{} -> {} forwarded out of port{out}", frame.src, frame.dst);
                ctx.send(out, bytes);
            }
            None => {
                let outs: Vec<PortId> = (0..self.ports).filter(|&p| p != port && self.linked[p]).collect();
                let why = if frame.dst.is_broadcast() {
                    "broadcast"
                } else if frame.dst.is_multicast() {
                    "multicast"
                } else {
                    "unknown destination"
                };
                let list: Vec<String> = outs.iter().map(|p| p.to_string()).collect();
                log!(Mac, self.name, "{} -> {}: {why}, flooding out of ports {}", frame.src, frame.dst, list.join(","));
                for p in outs {
                    ctx.send(p, bytes.clone());
                }
            }
        }
    }

    pub fn table(&self, now: Time) -> String {
        if self.table.is_empty() {
            return "(empty)\n".into();
        }
        let mut rows: Vec<_> = self.table.iter().collect();
        rows.sort_by_key(|(mac, (port, _))| (*port, **mac));
        let mut s = format!("{:<19}{:<8}{}\n", "mac address", "port", "age");
        for (mac, (port, seen)) in rows {
            let _ = writeln!(s, "{:<19}{:<8}{:.3}s", mac, format!("port{port}"), (now - seen) as f64 / SEC as f64);
        }
        s
    }
}
