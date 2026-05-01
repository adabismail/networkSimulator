use crate::datalink::switch::Switch;
use crate::node::Node;
use crate::sim::ctx::Ctx;
use crate::sim::event::{PortId, Timer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Host,
    Router,
    Switch,
    Bridge,
    Hub,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Host => "host",
            Kind::Router => "router",
            Kind::Switch => "switch",
            Kind::Bridge => "bridge",
            Kind::Hub => "hub",
        }
    }
}

// A hub has no state of its own: the physical layer treats every hub and the
// cables on it as one shared medium.
pub struct Hub {
    pub name: String,
    pub ports: usize,
}

#[allow(clippy::large_enum_variant)]
pub enum Device {
    Node(Node),
    Switch(Switch),
    Hub(Hub),
}

impl Device {
    pub fn name(&self) -> &str {
        match self {
            Device::Node(n) => &n.name,
            Device::Switch(s) => &s.name,
            Device::Hub(h) => &h.name,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Device::Node(n) if n.router => Kind::Router,
            Device::Node(_) => Kind::Host,
            Device::Switch(s) if s.bridge => Kind::Bridge,
            Device::Switch(_) => Kind::Switch,
            Device::Hub(_) => Kind::Hub,
        }
    }

    pub fn ports(&self) -> usize {
        match self {
            Device::Node(n) => n.ifaces.len(),
            Device::Switch(s) => s.ports(),
            Device::Hub(h) => h.ports,
        }
    }

    pub fn port_name(&self, port: PortId) -> String {
        match self {
            Device::Node(n) => n.ifaces[port].name.clone(),
            _ => format!("port{port}"),
        }
    }

    pub fn port_index(&self, name: &str) -> Option<PortId> {
        match self {
            Device::Node(n) => n.port_index(name),
            _ => name.trim_start_matches("port").parse::<usize>().ok().filter(|p| *p < self.ports()),
        }
    }

    pub fn set_linked(&mut self, port: PortId) {
        match self {
            Device::Node(n) => n.ifaces[port].linked = true,
            Device::Switch(s) => s.set_linked(port),
            Device::Hub(_) => {}
        }
    }

    pub fn on_frame(&mut self, port: PortId, bytes: Vec<u8>, ctx: &mut Ctx) {
        match self {
            Device::Node(n) => n.on_frame(port, bytes, ctx),
            Device::Switch(s) => s.on_frame(port, bytes, ctx),
            Device::Hub(_) => {}
        }
    }

    pub fn on_timer(&mut self, timer: Timer, ctx: &mut Ctx) {
        if let Device::Node(n) = self {
            n.on_timer(timer, ctx);
        }
    }
}
