pub mod ctx;
pub mod event;
pub mod time;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::datalink::mac::MacAddr;
use crate::datalink::switch::Switch;
use crate::devices::{Device, Hub, Kind};
use crate::log;
use crate::node::Node;
use crate::phy::{fmt_rate, Link, Phy};
use crate::rng::Rng;
use crate::scenario::{Command, DeviceKind, Endpoint, Scenario, Setup, Show};
use crate::topology;

use ctx::Ctx;
use event::{DevId, Event, PortId, Queue};
use time::{fmt_dur, Time, SEC};

pub struct Sim {
    title: String,
    now: Time,
    end: Time,
    queue: Queue,
    rng: Rng,
    devices: Vec<Device>,
    index: HashMap<String, DevId>,
    phy: Phy,
    setup: Vec<(usize, Setup)>,
    handled: u64,
}

fn endpoint(
    devices: &[Device],
    index: &HashMap<String, DevId>,
    taken: &mut HashSet<(DevId, PortId)>,
    ep: &Endpoint,
) -> Result<(DevId, PortId), String> {
    let id = *index.get(&ep.dev).ok_or_else(|| format!("unknown device {}", ep.dev))?;
    let dev = &devices[id];
    let port = match &ep.port {
        Some(p) => dev.port_index(p).ok_or_else(|| format!("{} has no port {p}", ep.dev))?,
        None => (0..dev.ports())
            .find(|p| !taken.contains(&(id, *p)))
            .ok_or_else(|| format!("{} has no free port left", ep.dev))?,
    };
    if !taken.insert((id, port)) {
        return Err(format!("{}:{} already has a cable", ep.dev, dev.port_name(port)));
    }
    Ok((id, port))
}

impl Sim {
    pub fn build(sc: Scenario, seed: u64) -> Result<Sim, String> {
        let mut devices = Vec::new();
        let mut index = HashMap::new();
        for d in &sc.devices {
            if index.contains_key(&d.name) {
                return Err(format!("line {}: {} is declared twice", d.line, d.name));
            }
            let id = devices.len();
            devices.push(match d.kind {
                DeviceKind::Host => Device::Node(Node::new(&d.name, id, 1, false)),
                DeviceKind::Router => Device::Node(Node::new(&d.name, id, d.ports, true)),
                DeviceKind::Switch => Device::Switch(Switch::new(&d.name, d.ports, false)),
                DeviceKind::Bridge => Device::Switch(Switch::new(&d.name, d.ports, true)),
                DeviceKind::Hub => Device::Hub(Hub { name: d.name.clone(), ports: d.ports }),
            });
            index.insert(d.name.clone(), id);
        }

        let mut taken = HashSet::new();
        let mut links = Vec::new();
        for l in &sc.links {
            let at = |e: String| format!("line {}: {e}", l.line);
            let a = endpoint(&devices, &index, &mut taken, &l.a).map_err(at)?;
            let b = endpoint(&devices, &index, &mut taken, &l.b).map_err(at)?;
            if a.0 == b.0 {
                return Err(format!("line {}: {} cannot be cabled to itself", l.line, l.a.dev));
            }
            links.push(Link::new(a, b, l.cfg.clone()));
        }
        for l in &links {
            devices[l.a.0].set_linked(l.a.1);
            devices[l.b.0].set_linked(l.b.1);
        }

        let names = devices.iter().map(|d| d.name().to_string()).collect();
        let port_names = devices.iter().map(|d| (0..d.ports()).map(|p| d.port_name(p)).collect()).collect();
        let hubs: Vec<bool> = devices.iter().map(|d| d.kind() == Kind::Hub).collect();
        let phy = Phy::new(names, port_names, &hubs, links);

        let last = sc.timeline.iter().map(|(t, _, _)| *t).max().unwrap_or(0);
        let mut queue = Queue::default();
        for (t, line, cmd) in sc.timeline {
            queue.push(t, Event::Cmd { line, cmd });
        }
        Ok(Sim {
            title: sc.title,
            now: 0,
            end: sc.end.unwrap_or(last + 60 * SEC),
            queue,
            rng: Rng::new(seed),
            devices,
            index,
            phy,
            setup: sc.setup,
            handled: 0,
        })
    }

    pub fn run(&mut self) -> Result<(), String> {
        log::set_time(0);
        log::banner(&self.title);
        for (line, s) in std::mem::take(&mut self.setup) {
            self.apply(s).map_err(|e| format!("line {line}: {e}"))?;
        }
        for id in 0..self.devices.len() {
            if matches!(&self.devices[id], Device::Node(n) if n.rip_enabled()) {
                self.with_device(id, |d, ctx| {
                    if let Device::Node(n) = d {
                        n.rip_start(ctx);
                    }
                });
            }
        }

        while let Some((at, ev)) = self.queue.pop() {
            if at > self.end {
                break;
            }
            self.now = at;
            log::set_time(at);
            self.handled += 1;
            match ev {
                Event::Phy(e) => self.phy.handle(e, at, &mut self.queue, &mut self.rng),
                Event::Frame { dev, port, bytes } => self.with_device(dev, |d, ctx| d.on_frame(port, bytes, ctx)),
                Event::Timer { dev, timer } => self.with_device(dev, |d, ctx| d.on_timer(timer, ctx)),
                Event::Cmd { line, cmd } => {
                    if let Err(e) = self.exec(cmd) {
                        log!(Sim, "sim", "line {line}: {e}");
                    }
                }
            }
        }

        let s = self.phy.stats;
        log!(
            Sim,
            "sim",
            "done after {} events: {} frames on the wire, {} collisions, {} hit by noise",
            self.handled,
            s.frames,
            s.collisions,
            s.corrupted
        );
        Ok(())
    }

    fn with_device<R>(&mut self, id: DevId, f: impl FnOnce(&mut Device, &mut Ctx) -> R) -> R {
        let mut ctx = Ctx::new(self.now, id, &mut self.rng, &mut self.queue);
        let r = f(&mut self.devices[id], &mut ctx);
        let out = std::mem::take(&mut ctx.out);
        for (port, bytes) in out {
            self.phy.send(id, port, bytes, self.now, &mut self.queue);
        }
        r
    }

    fn id(&self, name: &str) -> Result<DevId, String> {
        self.index.get(name).copied().ok_or_else(|| format!("unknown device {name}"))
    }

    fn node(&self, name: &str) -> Result<&Node, String> {
        match &self.devices[self.id(name)?] {
            Device::Node(n) => Ok(n),
            _ => Err(format!("{name} is not a host or router")),
        }
    }

    fn node_mut(&mut self, name: &str) -> Result<&mut Node, String> {
        let id = self.id(name)?;
        match &mut self.devices[id] {
            Device::Node(n) => Ok(n),
            _ => Err(format!("{name} is not a host or router")),
        }
    }

    fn on_node<R>(&mut self, name: &str, f: impl FnOnce(&mut Node, &mut Ctx) -> R) -> Result<R, String> {
        let id = self.id(name)?;
        if !matches!(self.devices[id], Device::Node(_)) {
            return Err(format!("{name} is not a host or router"));
        }
        Ok(self.with_device(id, |d, ctx| match d {
            Device::Node(n) => f(n, ctx),
            _ => unreachable!(),
        }))
    }

    fn apply(&mut self, s: Setup) -> Result<(), String> {
        match s {
            Setup::Ip { dev, port, cidr, gw } => {
                let node = self.node_mut(&dev)?;
                let p = match port {
                    Some(p) => node.port_index(&p).ok_or_else(|| format!("{dev} has no interface {p}"))?,
                    None => 0,
                };
                node.configure_ip(p, cidr, gw).map_err(|e| format!("{dev}: {e}"))
            }
            Setup::Route { dev, dest, via } => self.node_mut(&dev)?.add_static(dest, via),
            Setup::Rip(dev) => {
                let node = self.node_mut(&dev)?;
                if !node.router {
                    return Err(format!("{dev} is not a router, RIP stays off"));
                }
                node.enable_rip();
                Ok(())
            }
            Setup::File { dev, name, data } => {
                self.node_mut(&dev)?.add_file(&name, data);
                Ok(())
            }
            Setup::Serve { dev, service, replies } => self.node_mut(&dev)?.serve(&service, replies),
        }
    }

    fn mac_of(&self, name: &str) -> Result<MacAddr, String> {
        Ok(self.node(name)?.mac(0))
    }

    fn exec(&mut self, cmd: Command) -> Result<(), String> {
        match cmd {
            Command::Note(text) => log::note(&text),
            Command::Send { from, to, text } => {
                let dst = self.mac_of(&to)?;
                self.on_node(&from, |n, ctx| n.send_raw(dst, &text, ctx))?;
            }
            Command::Broadcast { from, text } => {
                self.on_node(&from, |n, ctx| n.send_raw(MacAddr::BROADCAST, &text, ctx))?;
            }
            Command::Arq { from, to, mode, window, frames, size, lose } => {
                let dst = self.mac_of(&to)?;
                self.on_node(&from, |n, ctx| n.start_arq(dst, mode, window, frames, size, lose, ctx))?;
            }
            Command::Ping { from, dst, count, ttl } => {
                self.on_node(&from, |n, ctx| n.ping(dst, count, ttl, ctx))?;
            }
            Command::Chat { from, dst, lines, opts } => {
                self.on_node(&from, |n, ctx| n.open_chat(dst, lines, opts, ctx))??;
            }
            Command::Ftp { from, dst, put, file, opts } => {
                self.on_node(&from, |n, ctx| n.open_ftp(dst, put, &file, opts, ctx))??;
            }
            Command::Show(what) => self.show(what)?,
            Command::Link { a, b, up } => {
                let (ia, ib) = (self.id(&a)?, self.id(&b)?);
                if !self.phy.set_link(ia, ib, up) {
                    return Err(format!("there is no cable between {a} and {b}"));
                }
                log!(Phy, "sim", "cable {a} <-> {b} is now {}", if up { "up" } else { "DOWN" });
            }
        }
        Ok(())
    }

    fn show(&self, what: Show) -> Result<(), String> {
        let (title, body) = match what {
            Show::Arp(d) => (format!("ARP cache of {d}"), self.node(&d)?.arp_table(self.now)),
            Show::Routes(d) => (format!("routing table of {d}"), self.node(&d)?.route_table(self.now)),
            Show::Mac(d) => match &self.devices[self.id(&d)?] {
                Device::Switch(s) => (format!("MAC address table of {d}"), s.table(self.now)),
                _ => return Err(format!("{d} is not a switch or bridge")),
            },
            Show::Domains => (
                "collision and broadcast domains".to_string(),
                topology::domains(&self.devices, &self.phy.links).render(),
            ),
            Show::Topology => ("topology".to_string(), self.topology()),
            Show::Stats => ("physical layer counters".to_string(), self.phy.stats.render()),
        };
        log::block(&title, &body);
        Ok(())
    }

    fn topology(&self) -> String {
        let mut s = String::new();
        for d in &self.devices {
            let _ = write!(s, "{} ({}", d.name(), d.kind().label());
            match d {
                Device::Node(n) => {
                    let _ = writeln!(s, ")");
                    s.push_str(&n.describe());
                }
                _ => {
                    let _ = writeln!(s, ", {} ports)", d.ports());
                }
            }
        }
        s.push_str("cables:\n");
        for l in &self.phy.links {
            let (a, b) = (&self.devices[l.a.0], &self.devices[l.b.0]);
            let shared = self.phy.is_shared(l.a.0, l.a.1) || self.phy.is_shared(l.b.0, l.b.1);
            let _ = writeln!(
                s,
                "  {}:{} <-> {}:{}  {}, {} delay, {}",
                a.name(),
                a.port_name(l.a.1),
                b.name(),
                b.port_name(l.b.1),
                fmt_rate(l.cfg.bandwidth),
                fmt_dur(l.cfg.delay),
                if shared { "half duplex, CSMA/CD" } else { "full duplex" }
            );
        }
        s
    }
}
