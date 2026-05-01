// Collision and broadcast domains, worked out from the cabling.
//
// Every cable starts as its own collision domain; cables meeting at a hub are
// merged. Broadcast domains merge cables at hubs, switches and bridges, and
// only routers keep them apart.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::devices::{Device, Kind};
use crate::phy::Link;

struct Dsu(Vec<usize>);

impl Dsu {
    fn new(n: usize) -> Dsu {
        Dsu((0..n).collect())
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a] = b;
    }
}

pub struct Domains {
    pub collision: Vec<Vec<String>>,
    pub broadcast: Vec<Vec<String>>,
}

pub fn domains(devices: &[Device], links: &[Link]) -> Domains {
    Domains {
        collision: group(devices, links, |k| k == Kind::Hub, true),
        broadcast: group(devices, links, |k| matches!(k, Kind::Hub | Kind::Switch | Kind::Bridge), false),
    }
}

fn group(devices: &[Device], links: &[Link], joins: impl Fn(Kind) -> bool, show_ports: bool) -> Vec<Vec<String>> {
    let mut dsu = Dsu::new(links.len());
    let mut first: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, l) in links.iter().enumerate() {
        for dev in [l.a.0, l.b.0] {
            if joins(devices[dev].kind()) {
                match first.get(&dev) {
                    Some(&j) => dsu.join(i, j),
                    None => {
                        first.insert(dev, i);
                    }
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (i, l) in links.iter().enumerate() {
        let root = dsu.find(i);
        let members = groups.entry(root).or_default();
        for (dev, port) in [l.a, l.b] {
            let d = &devices[dev];
            let label = match d.kind() {
                Kind::Host => d.name().to_string(),
                Kind::Router => format!("{}:{}", d.name(), d.port_name(port)),
                Kind::Switch | Kind::Bridge if show_ports => format!("{}:{}", d.name(), d.port_name(port)),
                _ => continue,
            };
            if !members.contains(&label) {
                members.push(label);
            }
        }
    }
    groups.into_values().filter(|g| !g.is_empty()).collect()
}

impl Domains {
    pub fn render(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "collision domains: {}", self.collision.len());
        for (i, g) in self.collision.iter().enumerate() {
            let _ = writeln!(s, "  {:>2}) {}", i + 1, g.join(" "));
        }
        let _ = writeln!(s, "broadcast domains: {}", self.broadcast.len());
        for (i, g) in self.broadcast.iter().enumerate() {
            let _ = writeln!(s, "  {:>2}) {}", i + 1, g.join(" "));
        }
        s
    }
}
