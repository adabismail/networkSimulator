use std::net::Ipv4Addr;

use super::{Node, Pending};
use crate::datalink::frame::{ETH_ARP, ETH_IPV4};
use crate::datalink::mac::MacAddr;
use crate::net::arp::{ArpPacket, REPLY, REQUEST};
use crate::net::icmp::{self, Icmp};
use crate::net::ipv4::{proto_name, Ipv4Packet, DEFAULT_TTL, PROTO_ICMP, PROTO_TCP, PROTO_UDP};
use crate::net::rip::{RIP_GROUP, RIP_PORT};
use crate::sim::ctx::Ctx;
use crate::sim::event::{PortId, Timer};
use crate::sim::time::{fmt_dur, Time, SEC};
use crate::transport::udp::Datagram;

const ARP_RETRY: Time = SEC;
const ARP_TRIES: u32 = 3;
const PING_ID: u16 = 0x4e53;

impl Node {
    pub(super) fn ip_input(&mut self, port: PortId, payload: &[u8], ctx: &mut Ctx) {
        let pkt = match Ipv4Packet::decode(payload) {
            Ok(p) => p,
            Err(e) => {
                log!(Net, self.name, "bad datagram dropped: {e}");
                return;
            }
        };
        if self.accepts(port, pkt.dst) {
            if pkt.dst != RIP_GROUP {
                log!(Net, self.name, "{} -> {} {}, ttl {}: for me", pkt.src, pkt.dst, proto_name(pkt.proto), pkt.ttl);
            }
            match pkt.proto {
                PROTO_ICMP => self.icmp_input(&pkt, ctx),
                PROTO_UDP => self.udp_input(port, &pkt, ctx),
                PROTO_TCP => self.tcp_input(&pkt, ctx),
                p => log!(Net, self.name, "no handler for protocol {p}"),
            }
        } else if self.router {
            self.forward(pkt, ctx);
        } else {
            log!(Net, self.name, "datagram for {} is not mine, dropped", pkt.dst);
        }
    }

    fn accepts(&self, port: PortId, dst: Ipv4Addr) -> bool {
        if dst.is_broadcast() {
            return true;
        }
        if dst == RIP_GROUP {
            return self.rip.is_some();
        }
        if self.ifaces.iter().any(|f| f.ip.is_some_and(|c| c.addr == dst)) {
            return true;
        }
        self.ifaces[port].ip.is_some_and(|c| c.prefix < 31 && c.broadcast() == dst)
    }

    fn forward(&mut self, mut pkt: Ipv4Packet, ctx: &mut Ctx) {
        if pkt.ttl <= 1 {
            log!(Net, self.name, "TTL ran out on {} -> {}, dropped", pkt.src, pkt.dst);
            self.icmp_error(&pkt, icmp::TIME_EXCEEDED, 0, ctx);
            return;
        }
        let Some(route) = self.routes.lookup(pkt.dst).cloned() else {
            log!(Net, self.name, "no route to {}, dropped", pkt.dst);
            self.icmp_error(&pkt, icmp::UNREACHABLE, 0, ctx);
            return;
        };
        pkt.ttl -= 1;
        let hop = route.via.unwrap_or(pkt.dst);
        let via = match route.via {
            Some(v) => format!("next hop {v}"),
            None => "delivering directly".to_string(),
        };
        log!(
            Net,
            self.name,
            "forward {} -> {}: best match {} ({}), out {} {via}, ttl now {}",
            pkt.src,
            pkt.dst,
            route.dest,
            route.origin.name(),
            self.ifaces[route.iface].name,
            pkt.ttl
        );
        self.output(route.iface, hop, pkt.encode(), false, ctx);
    }

    pub(super) fn send_ip(&mut self, mut pkt: Ipv4Packet, damaged: bool, ctx: &mut Ctx) {
        let Some(route) = self.routes.lookup(pkt.dst).cloned() else {
            log!(Net, self.name, "no route to {}, datagram dropped", pkt.dst);
            return;
        };
        if pkt.src.is_unspecified() {
            match self.ifaces[route.iface].ip {
                Some(c) => pkt.src = c.addr,
                None => return,
            }
        }
        self.ip_id = self.ip_id.wrapping_add(1);
        pkt.id = self.ip_id;
        let hop = route.via.unwrap_or(pkt.dst);
        log!(
            Net,
            self.name,
            "{} -> {} {} id={} ttl={} ({} bytes), out {} to {hop}",
            pkt.src,
            pkt.dst,
            proto_name(pkt.proto),
            pkt.id,
            pkt.ttl,
            20 + pkt.payload.len(),
            self.ifaces[route.iface].name
        );
        self.output(route.iface, hop, pkt.encode(), damaged, ctx);
    }

    pub(super) fn send_local(&mut self, port: PortId, pkt: Ipv4Packet, ctx: &mut Ctx) {
        let dst = if pkt.dst.is_broadcast() { MacAddr::BROADCAST } else { MacAddr::multicast(pkt.dst) };
        self.frame_out(port, dst, ETH_IPV4, pkt.encode(), false, ctx);
    }

    fn output(&mut self, port: PortId, hop: Ipv4Addr, bytes: Vec<u8>, damaged: bool, ctx: &mut Ctx) {
        if let Some(mac) = self.arp.get(hop, ctx.now) {
            self.frame_out(port, mac, ETH_IPV4, bytes, damaged, ctx);
            return;
        }
        if let Some(p) = self.pending.get_mut(&hop) {
            p.queue.push((bytes, damaged));
            return;
        }
        log!(Arp, self.name, "no cache entry for {hop}, holding the datagram");
        self.pending.insert(hop, Pending { iface: port, queue: vec![(bytes, damaged)], tries: 1 });
        self.arp_request(port, hop, ctx);
        ctx.after(ARP_RETRY, Timer::ArpRetry(hop));
    }

    fn arp_request(&mut self, port: PortId, target: Ipv4Addr, ctx: &mut Ctx) {
        let Some(me) = self.ifaces[port].ip else { return };
        let req = ArpPacket {
            op: REQUEST,
            sender_mac: self.ifaces[port].mac,
            sender_ip: me.addr,
            target_mac: MacAddr::ZERO,
            target_ip: target,
        };
        log!(Arp, self.name, "who has {target}? tell {}", me.addr);
        self.frame_out(port, MacAddr::BROADCAST, ETH_ARP, req.encode(), false, ctx);
    }

    pub(super) fn arp_retry(&mut self, ip: Ipv4Addr, ctx: &mut Ctx) {
        let Some(p) = self.pending.get_mut(&ip) else { return };
        if p.tries >= ARP_TRIES {
            let n = p.queue.len();
            self.pending.remove(&ip);
            log!(Arp, self.name, "{ip} never answered, dropping {n} held datagram(s)");
            return;
        }
        p.tries += 1;
        let port = p.iface;
        self.arp_request(port, ip, ctx);
        ctx.after(ARP_RETRY, Timer::ArpRetry(ip));
    }

    pub(super) fn arp_input(&mut self, port: PortId, payload: &[u8], ctx: &mut Ctx) {
        let pkt = match ArpPacket::decode(payload) {
            Ok(p) => p,
            Err(e) => {
                log!(Arp, self.name, "{e}");
                return;
            }
        };
        let Some(me) = self.ifaces[port].ip else { return };
        let for_me = pkt.target_ip == me.addr;
        let known = self.arp.get(pkt.sender_ip, ctx.now).is_some();
        if (for_me || known) && self.arp.put(pkt.sender_ip, pkt.sender_mac, ctx.now) {
            log!(Arp, self.name, "cached {} -> {}", pkt.sender_ip, pkt.sender_mac);
        }
        match pkt.op {
            REQUEST if for_me => {
                let mac = self.ifaces[port].mac;
                log!(Arp, self.name, "{} asks for {}, replying {} is at {mac}", pkt.sender_ip, me.addr, me.addr);
                let reply = ArpPacket {
                    op: REPLY,
                    sender_mac: mac,
                    sender_ip: me.addr,
                    target_mac: pkt.sender_mac,
                    target_ip: pkt.sender_ip,
                };
                self.frame_out(port, pkt.sender_mac, ETH_ARP, reply.encode(), false, ctx);
            }
            REQUEST => log!(Arp, self.name, "request for {} is not about me, ignored", pkt.target_ip),
            REPLY => log!(Arp, self.name, "reply: {} is at {}", pkt.sender_ip, pkt.sender_mac),
            op => log!(Arp, self.name, "unknown ARP operation {op}"),
        }
        if let Some(p) = self.pending.remove(&pkt.sender_ip) {
            log!(Arp, self.name, "releasing {} datagram(s) held for {}", p.queue.len(), pkt.sender_ip);
            for (bytes, damaged) in p.queue {
                self.frame_out(p.iface, pkt.sender_mac, ETH_IPV4, bytes, damaged, ctx);
            }
        }
    }

    fn icmp_input(&mut self, pkt: &Ipv4Packet, ctx: &mut Ctx) {
        let msg = match Icmp::decode(&pkt.payload) {
            Ok(m) => m,
            Err(e) => {
                log!(Icmp, self.name, "{e}");
                return;
            }
        };
        match msg.kind {
            icmp::ECHO_REQUEST => {
                log!(Icmp, self.name, "echo request from {} seq {}, replying", pkt.src, msg.seq);
                let reply = Icmp { kind: icmp::ECHO_REPLY, code: 0, id: msg.id, seq: msg.seq, data: msg.data };
                self.send_ip(Ipv4Packet::new(pkt.dst, pkt.src, PROTO_ICMP, reply.encode()), false, ctx);
            }
            icmp::ECHO_REPLY => {
                let rtt = self.pings.remove(&msg.seq).map(|t| fmt_dur(ctx.now - t)).unwrap_or_else(|| "?".into());
                log!(Icmp, self.name, "reply from {}: seq {} ttl {} time {rtt}", pkt.src, msg.seq, pkt.ttl);
            }
            icmp::TIME_EXCEEDED => log!(Icmp, self.name, "{} reports: time exceeded in transit", pkt.src),
            icmp::UNREACHABLE => {
                let what = match msg.code {
                    0 => "network",
                    1 => "host",
                    3 => "port",
                    _ => "destination",
                };
                log!(Icmp, self.name, "{} reports: {what} unreachable", pkt.src);
            }
            k => log!(Icmp, self.name, "ignoring ICMP type {k}"),
        }
    }

    fn icmp_error(&mut self, orig: &Ipv4Packet, kind: u8, code: u8, ctx: &mut Ctx) {
        if orig.proto == PROTO_ICMP {
            if let Ok(m) = Icmp::decode(&orig.payload) {
                if m.kind != icmp::ECHO_REQUEST && m.kind != icmp::ECHO_REPLY {
                    return;
                }
            }
        }
        let raw = orig.encode();
        let msg = Icmp { kind, code, id: 0, seq: 0, data: raw[..raw.len().min(28)].to_vec() };
        self.send_ip(Ipv4Packet::new(Ipv4Addr::UNSPECIFIED, orig.src, PROTO_ICMP, msg.encode()), false, ctx);
    }

    pub fn ping(&mut self, dst: Ipv4Addr, count: u16, ttl: u8, ctx: &mut Ctx) {
        self.ping_once(dst, ttl, 1, count.max(1), ctx);
    }

    pub(super) fn ping_once(&mut self, dst: Ipv4Addr, ttl: u8, seq: u16, left: u16, ctx: &mut Ctx) {
        let msg = Icmp { kind: icmp::ECHO_REQUEST, code: 0, id: PING_ID, seq, data: b"netsim echo".to_vec() };
        if ttl == DEFAULT_TTL {
            log!(Icmp, self.name, "echo request to {dst}, seq {seq}");
        } else {
            log!(Icmp, self.name, "echo request to {dst}, seq {seq}, ttl {ttl}");
        }
        self.pings.insert(seq, ctx.now);
        let mut pkt = Ipv4Packet::new(Ipv4Addr::UNSPECIFIED, dst, PROTO_ICMP, msg.encode());
        pkt.ttl = ttl;
        self.send_ip(pkt, false, ctx);
        if left > 1 {
            ctx.after(SEC, Timer::Ping { dst, ttl, seq: seq + 1, left: left - 1 });
        }
    }

    fn udp_input(&mut self, port: PortId, pkt: &Ipv4Packet, ctx: &mut Ctx) {
        let dg = match Datagram::decode(pkt.src, pkt.dst, &pkt.payload) {
            Ok(d) => d,
            Err(e) => {
                log!(Udp, self.name, "datagram from {} dropped: {e}", pkt.src);
                return;
            }
        };
        if dg.dst_port == RIP_PORT && self.rip.is_some() {
            self.rip_input(port, pkt.src, &dg.payload, ctx);
            return;
        }
        log!(Udp, self.name, "nothing on udp/{}", dg.dst_port);
        if !pkt.dst.is_broadcast() && !pkt.dst.is_multicast() {
            self.icmp_error(pkt, icmp::UNREACHABLE, 3, ctx);
        }
    }
}
