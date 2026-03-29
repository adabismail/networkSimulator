use std::fmt::Write;
use std::net::Ipv4Addr;

use super::ipv4::Cidr;
use crate::sim::time::{Time, SEC};

pub const INFINITY: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Connected,
    Static,
    Rip,
}

impl Origin {
    pub fn code(self) -> char {
        match self {
            Origin::Connected => 'C',
            Origin::Static => 'S',
            Origin::Rip => 'R',
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Origin::Connected => "connected",
            Origin::Static => "static",
            Origin::Rip => "RIP",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Origin::Connected => 0,
            Origin::Static => 1,
            Origin::Rip => 2,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Route {
    pub dest: Cidr,
    pub via: Option<Ipv4Addr>,
    pub iface: usize,
    pub origin: Origin,
    pub metric: u32,
    pub updated: Time,
}

#[derive(Default)]
pub struct RoutingTable {
    pub routes: Vec<Route>,
}

impl RoutingTable {
    // longest prefix wins; on a tie prefer connected, then static, then the lower metric
    pub fn lookup(&self, ip: Ipv4Addr) -> Option<&Route> {
        self.routes.iter().filter(|r| r.metric < INFINITY && r.dest.contains(ip)).min_by(|a, b| {
            b.dest.prefix.cmp(&a.dest.prefix).then(a.origin.rank().cmp(&b.origin.rank())).then(a.metric.cmp(&b.metric))
        })
    }

    pub fn position(&self, dest: Cidr) -> Option<usize> {
        self.routes.iter().position(|r| r.dest == dest)
    }

    pub fn insert(&mut self, route: Route) {
        match self.routes.iter().position(|r| r.dest == route.dest && r.origin == route.origin) {
            Some(i) => self.routes[i] = route,
            None => self.routes.push(route),
        }
    }

    pub fn render(&self, ifaces: &[String], now: Time) -> String {
        let mut rows: Vec<&Route> = self.routes.iter().collect();
        rows.sort_by(|a, b| {
            b.dest.prefix.cmp(&a.dest.prefix).then(u32::from(a.dest.addr).cmp(&u32::from(b.dest.addr)))
        });
        let mut s = format!("   {:<20}{:<17}{:<7}{:<8}{}\n", "destination", "next hop", "iface", "metric", "age");
        for r in rows {
            let via = r.via.map(|v| v.to_string()).unwrap_or_else(|| "directly".into());
            let age = if r.origin == Origin::Rip { format!("{}s", (now - r.updated) / SEC) } else { "-".into() };
            let metric = if r.metric >= INFINITY { "inf".to_string() } else { r.metric.to_string() };
            let _ =
                writeln!(s, "{}  {:<20}{:<17}{:<7}{:<8}{}", r.origin.code(), r.dest, via, ifaces[r.iface], metric, age);
        }
        s.push_str("(C connected, S static, R learned by RIP)\n");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(dest: &str, iface: usize) -> Route {
        Route { dest: Cidr::parse(dest).unwrap(), via: None, iface, origin: Origin::Static, metric: 1, updated: 0 }
    }

    #[test]
    fn longest_prefix_wins() {
        let mut t = RoutingTable::default();
        t.insert(route("0.0.0.0/0", 0));
        t.insert(route("10.0.0.0/8", 1));
        t.insert(route("10.20.30.0/24", 2));
        assert_eq!(t.lookup(Ipv4Addr::new(10, 20, 30, 40)).unwrap().iface, 2);
        assert_eq!(t.lookup(Ipv4Addr::new(10, 5, 0, 1)).unwrap().iface, 1);
        assert_eq!(t.lookup(Ipv4Addr::new(8, 8, 8, 8)).unwrap().iface, 0);
    }
}
