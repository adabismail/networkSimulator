use std::collections::HashMap;
use std::fmt::Write;
use std::net::Ipv4Addr;

use crate::datalink::mac::MacAddr;
use crate::sim::time::{Time, SEC};

pub const REQUEST: u16 = 1;
pub const REPLY: u16 = 2;

pub struct ArpPacket {
    pub op: u16,
    pub sender_mac: MacAddr,
    pub sender_ip: Ipv4Addr,
    pub target_mac: MacAddr,
    pub target_ip: Ipv4Addr,
}

impl ArpPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(28);
        b.extend_from_slice(&1u16.to_be_bytes());
        b.extend_from_slice(&0x0800u16.to_be_bytes());
        b.push(6);
        b.push(4);
        b.extend_from_slice(&self.op.to_be_bytes());
        b.extend_from_slice(&self.sender_mac.0);
        b.extend_from_slice(&self.sender_ip.octets());
        b.extend_from_slice(&self.target_mac.0);
        b.extend_from_slice(&self.target_ip.octets());
        b
    }

    pub fn decode(b: &[u8]) -> Result<ArpPacket, String> {
        if b.len() < 28 {
            return Err("truncated ARP packet".into());
        }
        if b[0..2] != [0, 1] || b[2..4] != [0x08, 0x00] || b[4] != 6 || b[5] != 4 {
            return Err("not Ethernet/IPv4 ARP".into());
        }
        Ok(ArpPacket {
            op: u16::from_be_bytes([b[6], b[7]]),
            sender_mac: MacAddr::from_slice(&b[8..14]),
            sender_ip: Ipv4Addr::new(b[14], b[15], b[16], b[17]),
            target_mac: MacAddr::from_slice(&b[18..24]),
            target_ip: Ipv4Addr::new(b[24], b[25], b[26], b[27]),
        })
    }
}

pub struct ArpCache {
    entries: HashMap<Ipv4Addr, (MacAddr, Time)>,
    ttl: Time,
}

impl ArpCache {
    pub fn new(ttl: Time) -> ArpCache {
        ArpCache { entries: HashMap::new(), ttl }
    }

    pub fn get(&self, ip: Ipv4Addr, now: Time) -> Option<MacAddr> {
        self.entries.get(&ip).filter(|(_, t)| now.saturating_sub(*t) < self.ttl).map(|(m, _)| *m)
    }

    pub fn put(&mut self, ip: Ipv4Addr, mac: MacAddr, now: Time) -> bool {
        let fresh = self.get(ip, now) != Some(mac);
        self.entries.insert(ip, (mac, now));
        fresh
    }

    pub fn render(&self, now: Time) -> String {
        let mut rows: Vec<_> = self.entries.iter().filter(|(_, (_, t))| now.saturating_sub(*t) < self.ttl).collect();
        if rows.is_empty() {
            return "(empty)\n".into();
        }
        rows.sort_by_key(|(ip, _)| u32::from(**ip));
        let mut s = format!("{:<17}{:<19}{}\n", "ip address", "mac address", "age");
        for (ip, (mac, t)) in rows {
            let _ = writeln!(s, "{:<17}{:<19}{:.3}s", ip.to_string(), mac, (now - t) as f64 / SEC as f64);
        }
        s
    }
}
