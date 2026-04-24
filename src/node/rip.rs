use std::net::Ipv4Addr;

use super::{Node, RipState};
use crate::net::ipv4::{Ipv4Packet, PROTO_UDP};
use crate::net::rip::{RipEntry, RipMessage, GARBAGE, REQUEST, RESPONSE, RIP_GROUP, RIP_PORT, TIMEOUT, UPDATE_EVERY};
use crate::net::route::{Origin, Route, INFINITY};
use crate::sim::ctx::Ctx;
use crate::sim::event::{PortId, Timer};
use crate::sim::time::{Time, MS, SEC};
use crate::transport::udp::Datagram;

const AGE_CHECK: Time = 5 * SEC;

impl Node {
    pub fn enable_rip(&mut self) {
        self.rip.get_or_insert_with(RipState::default);
    }

    pub fn rip_enabled(&self) -> bool {
        self.rip.is_some()
    }

    pub fn rip_start(&mut self, ctx: &mut Ctx) {
        let Some(state) = self.rip.as_mut() else { return };
        if state.started {
            return;
        }
        state.started = true;
        let ports = self.rip_ports();
        let names: Vec<&str> = ports.iter().map(|&p| self.ifaces[p].name.as_str()).collect();
        log!(Rip, self.name, "RIPv2 running on {}, asking neighbours for their tables", names.join(", "));
        for port in ports {
            self.rip_send(port, RipMessage { command: REQUEST, entries: Vec::new() }, ctx);
        }
        let first = MS + ctx.rng.below(300) * MS;
        ctx.after(first, Timer::RipUpdate);
        ctx.after(AGE_CHECK, Timer::RipAge);
    }

    fn rip_ports(&self) -> Vec<PortId> {
        (0..self.ifaces.len()).filter(|&p| self.ifaces[p].ip.is_some() && self.ifaces[p].linked).collect()
    }

    fn rip_send(&mut self, port: PortId, msg: RipMessage, ctx: &mut Ctx) {
        let Some(me) = self.ifaces[port].ip else { return };
        let dg = Datagram { src_port: RIP_PORT, dst_port: RIP_PORT, payload: msg.encode() };
        let mut pkt = Ipv4Packet::new(me.addr, RIP_GROUP, PROTO_UDP, dg.encode(me.addr, RIP_GROUP));
        pkt.ttl = 1;
        self.send_local(port, pkt, ctx);
    }

    fn rip_advertise(&mut self, port: PortId, why: &str, ctx: &mut Ctx) {
        // split horizon with poisoned reverse
        let entries: Vec<RipEntry> = self
            .routes
            .routes
            .iter()
            .filter(|r| r.origin != Origin::Static)
            .map(|r| RipEntry {
                dest: r.dest,
                next_hop: Ipv4Addr::UNSPECIFIED,
                metric: if r.origin == Origin::Rip && r.iface == port { INFINITY } else { r.metric.min(INFINITY) },
            })
            .collect();
        log!(Rip, self.name, "{why} update out of {}: {} route(s)", self.ifaces[port].name, entries.len());
        self.rip_send(port, RipMessage { command: RESPONSE, entries }, ctx);
    }

    fn rip_update(&mut self, why: &str, ctx: &mut Ctx) {
        for port in self.rip_ports() {
            self.rip_advertise(port, why, ctx);
        }
    }

    pub(super) fn rip_input(&mut self, port: PortId, from: Ipv4Addr, payload: &[u8], ctx: &mut Ctx) {
        let msg = match RipMessage::decode(payload) {
            Ok(m) => m,
            Err(e) => {
                log!(Rip, self.name, "bad message from {from}: {e}");
                return;
            }
        };
        if msg.command == REQUEST {
            log!(Rip, self.name, "{from} asked for our table");
            self.rip_advertise(port, "requested", ctx);
            return;
        }
        if msg.command != RESPONSE {
            return;
        }

        let now = ctx.now;
        let mut changes = Vec::new();
        for e in msg.entries {
            let metric = (e.metric + 1).min(INFINITY);
            let dest = e.dest.net();
            match self.routes.position(dest) {
                None if metric < INFINITY => {
                    self.routes.routes.push(Route {
                        dest,
                        via: Some(from),
                        iface: port,
                        origin: Origin::Rip,
                        metric,
                        updated: now,
                    });
                    changes.push(format!("learned {dest} via {from}, metric {metric}"));
                }
                None => {}
                Some(i) => {
                    let r = &mut self.routes.routes[i];
                    if r.origin != Origin::Rip {
                        continue;
                    }
                    if r.via == Some(from) {
                        if metric < INFINITY || r.metric < INFINITY {
                            r.updated = now;
                        }
                        if metric != r.metric {
                            changes.push(if metric >= INFINITY {
                                format!("{dest} withdrawn by {from}")
                            } else {
                                format!("{dest} via {from} now metric {metric}")
                            });
                            r.metric = metric;
                        }
                    } else if metric < r.metric {
                        changes
                            .push(format!("{dest} now via {from}, metric {metric} (was {})", r.metric.min(INFINITY)));
                        r.via = Some(from);
                        r.iface = port;
                        r.metric = metric;
                        r.updated = now;
                    }
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        for c in &changes {
            log!(Rip, self.name, "{c}");
        }
        self.rip_trigger(ctx);
    }

    fn rip_trigger(&mut self, ctx: &mut Ctx) {
        if let Some(s) = self.rip.as_mut() {
            if !s.triggered {
                s.triggered = true;
                ctx.after(SEC, Timer::RipTriggered);
            }
        }
    }

    pub(super) fn rip_timer(&mut self, timer: Timer, ctx: &mut Ctx) {
        match timer {
            Timer::RipUpdate => {
                self.rip_update("periodic", ctx);
                ctx.after(UPDATE_EVERY, Timer::RipUpdate);
            }
            Timer::RipTriggered => {
                if let Some(s) = self.rip.as_mut() {
                    s.triggered = false;
                }
                self.rip_update("triggered", ctx);
            }
            Timer::RipAge => {
                let now = ctx.now;
                let mut changed = false;
                for r in self.routes.routes.iter_mut().filter(|r| r.origin == Origin::Rip) {
                    if r.metric < INFINITY && now - r.updated >= TIMEOUT {
                        log!(
                            Rip,
                            self.name,
                            "{} via {} not refreshed for 180s, marking unreachable",
                            r.dest,
                            r.via.unwrap_or(Ipv4Addr::UNSPECIFIED)
                        );
                        r.metric = INFINITY;
                        r.updated = now;
                        changed = true;
                    }
                }
                let before = self.routes.routes.len();
                self.routes
                    .routes
                    .retain(|r| !(r.origin == Origin::Rip && r.metric >= INFINITY && now - r.updated >= GARBAGE));
                let gone = before - self.routes.routes.len();
                if gone > 0 {
                    log!(Rip, self.name, "garbage-collected {gone} dead route(s)");
                }
                if changed {
                    self.rip_trigger(ctx);
                }
                ctx.after(AGE_CHECK, Timer::RipAge);
            }
            _ => {}
        }
    }
}
