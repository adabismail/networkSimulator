// Hosts and routers share one implementation: a router is a node that
// forwards datagrams it isn't the destination of.

mod ip;
mod l2;
mod rip;
mod sockets;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::net::Ipv4Addr;
use std::rc::Rc;

use crate::app::{App, FileStore};
use crate::datalink::frame::{type_name, Frame, ETH_ARP, ETH_ARQ, ETH_IPV4, ETH_RAW};
use crate::datalink::llc::Llc;
use crate::datalink::mac::MacAddr;
use crate::net::arp::ArpCache;
use crate::net::ipv4::Cidr;
use crate::net::rip::RIP_GROUP;
use crate::net::route::{Origin, Route, RoutingTable};
use crate::sim::ctx::Ctx;
use crate::sim::event::{PortId, Timer};
use crate::sim::time::{Time, SEC};
use crate::transport::tcp::Tcp;

pub struct Iface {
    pub name: String,
    pub mac: MacAddr,
    pub ip: Option<Cidr>,
    pub linked: bool,
}

struct Pending {
    iface: PortId,
    queue: Vec<(Vec<u8>, bool)>,
    tries: u32,
}

#[derive(Default)]
struct RipState {
    started: bool,
    triggered: bool,
}

pub struct Node {
    pub name: String,
    pub router: bool,
    pub ifaces: Vec<Iface>,
    routes: RoutingTable,
    arp: ArpCache,
    pending: HashMap<Ipv4Addr, Pending>,
    rip: Option<RipState>,
    tcp: Tcp,
    apps: Vec<Box<dyn App>>,
    llc: Llc,
    files: FileStore,
    ip_id: u16,
    pings: HashMap<u16, Time>,
}

impl Node {
    pub fn new(name: &str, id: usize, ports: usize, router: bool) -> Node {
        let ifaces = (0..ports)
            .map(|p| Iface { name: format!("eth{p}"), mac: MacAddr::assign(id, p), ip: None, linked: false })
            .collect();
        Node {
            name: name.to_string(),
            router,
            ifaces,
            routes: RoutingTable::default(),
            arp: ArpCache::new(300 * SEC),
            pending: HashMap::new(),
            rip: None,
            tcp: Tcp::default(),
            apps: Vec::new(),
            llc: Llc::default(),
            files: Rc::new(RefCell::new(BTreeMap::new())),
            ip_id: 0,
            pings: HashMap::new(),
        }
    }

    pub fn port_index(&self, name: &str) -> Option<PortId> {
        self.ifaces
            .iter()
            .position(|i| i.name == name)
            .or_else(|| name.parse::<usize>().ok().filter(|p| *p < self.ifaces.len()))
    }

    pub fn mac(&self, port: PortId) -> MacAddr {
        self.ifaces[port].mac
    }

    pub fn configure_ip(&mut self, port: PortId, cidr: Cidr, gateway: Option<Ipv4Addr>) -> Result<(), String> {
        cidr.check_host()?;
        if let Some(other) =
            self.ifaces.iter().enumerate().find(|(i, f)| *i != port && f.ip.is_some_and(|c| c.net() == cidr.net()))
        {
            return Err(format!("{} is already on {} ({})", self.name, cidr.net(), other.1.name));
        }
        self.ifaces[port].ip = Some(cidr);
        self.routes.routes.retain(|r| !(r.origin == Origin::Connected && r.iface == port));
        self.routes.insert(Route {
            dest: cidr.net(),
            via: None,
            iface: port,
            origin: Origin::Connected,
            metric: 1,
            updated: 0,
        });
        if let Some(gw) = gateway {
            if !cidr.contains(gw) {
                return Err(format!("gateway {gw} is not inside {}", cidr.net()));
            }
            let default = Cidr::new(Ipv4Addr::UNSPECIFIED, 0);
            self.routes.insert(Route {
                dest: default,
                via: Some(gw),
                iface: port,
                origin: Origin::Static,
                metric: 1,
                updated: 0,
            });
        }
        Ok(())
    }

    pub fn add_static(&mut self, dest: Cidr, via: Ipv4Addr) -> Result<(), String> {
        let iface = self
            .ifaces
            .iter()
            .position(|f| f.ip.is_some_and(|c| c.contains(via)))
            .ok_or_else(|| format!("{}: next hop {via} is not on any of its networks", self.name))?;
        self.routes.insert(Route {
            dest: dest.net(),
            via: Some(via),
            iface,
            origin: Origin::Static,
            metric: 1,
            updated: 0,
        });
        Ok(())
    }

    pub fn add_file(&mut self, name: &str, data: Vec<u8>) {
        self.files.borrow_mut().insert(name.to_string(), data);
    }

    fn subscribed(&self, mac: MacAddr) -> bool {
        self.rip.is_some() && mac == MacAddr::multicast(RIP_GROUP)
    }

    pub fn on_frame(&mut self, port: PortId, bytes: Vec<u8>, ctx: &mut Ctx) {
        let ifn = self.ifaces[port].name.clone();
        let frame = match Frame::decode(&bytes) {
            Ok(f) => f,
            Err(e) => {
                log!(Phy, self.name, "{ifn}: received {} bits", bytes.len() * 8);
                log!(Mac, self.name, "{ifn}: {e}, frame discarded");
                return;
            }
        };
        // the NIC filters multicast groups it hasn't joined without bothering the host
        if frame.dst.is_multicast() && !frame.dst.is_broadcast() && !self.subscribed(frame.dst) {
            return;
        }
        log!(Phy, self.name, "{ifn}: received {} bits", bytes.len() * 8);
        if frame.dst != self.ifaces[port].mac && !frame.dst.is_multicast() {
            log!(Mac, self.name, "{ifn}: frame for {} is not mine, discarded", frame.dst);
            return;
        }
        log!(Mac, self.name, "{ifn}: accepted {} frame from {} (FCS ok)", type_name(frame.ethertype), frame.src);
        match frame.ethertype {
            ETH_RAW => self.raw_input(port, &frame),
            ETH_ARQ => self.arq_input(frame.src, &frame.payload, ctx),
            ETH_ARP => self.arp_input(port, &frame.payload, ctx),
            ETH_IPV4 => self.ip_input(port, &frame.payload, ctx),
            t => log!(Mac, self.name, "{ifn}: no handler for ethertype {t:#06x}"),
        }
    }

    pub fn on_timer(&mut self, timer: Timer, ctx: &mut Ctx) {
        match timer {
            Timer::ArpRetry(ip) => self.arp_retry(ip, ctx),
            Timer::RipUpdate | Timer::RipTriggered | Timer::RipAge => self.rip_timer(timer, ctx),
            Timer::Ping { dst, ttl, seq, left } => self.ping_once(dst, ttl, seq, left, ctx),
            Timer::Arq { session, key, gen } => self.arq_timer(session, key, gen, ctx),
            Timer::Tcp { conn, key, gen } => self.tcp_timer(conn, key, gen, ctx),
        }
    }

    fn frame_out(
        &mut self,
        port: PortId,
        dst: MacAddr,
        ethertype: u16,
        payload: Vec<u8>,
        damaged: bool,
        ctx: &mut Ctx,
    ) {
        let iface = &self.ifaces[port];
        let frame = Frame { dst, src: iface.mac, ethertype, payload };
        let mut bytes = frame.encode();
        log!(
            Mac,
            self.name,
            "{}: {} frame for {}, {} bytes with FCS {:08x}",
            iface.name,
            type_name(ethertype),
            dst,
            bytes.len(),
            Frame::fcs(&bytes)
        );
        if damaged {
            let at = 14 + ctx.rng.below((bytes.len() - 18) as u64) as usize;
            bytes[at] ^= 1 << ctx.rng.below(8);
        }
        ctx.send(port, bytes);
    }

    pub fn describe(&self) -> String {
        let mut s = String::new();
        for f in &self.ifaces {
            let ip = match f.ip {
                Some(c) => format!("{c}  (mask {}, class {})", c.netmask(), c.class()),
                None => "no address".into(),
            };
            let _ = writeln!(s, "  {:<5} {}  {}{}", f.name, f.mac, ip, if f.linked { "" } else { "  [not connected]" });
        }
        s
    }

    pub fn route_table(&self, now: Time) -> String {
        let names: Vec<String> = self.ifaces.iter().map(|f| f.name.clone()).collect();
        self.routes.render(&names, now)
    }

    pub fn arp_table(&self, now: Time) -> String {
        self.arp.render(now)
    }
}
