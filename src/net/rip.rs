// RIP version 2 (RFC 2453) messages. The protocol logic lives in node/rip.rs.

use std::net::Ipv4Addr;

use super::ipv4::Cidr;
use crate::sim::time::{Time, SEC};

pub const RIP_PORT: u16 = 520;
pub const RIP_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 9);
pub const REQUEST: u8 = 1;
pub const RESPONSE: u8 = 2;
pub const UPDATE_EVERY: Time = 30 * SEC;
pub const TIMEOUT: Time = 180 * SEC;
pub const GARBAGE: Time = 120 * SEC;

pub struct RipEntry {
    pub dest: Cidr,
    pub next_hop: Ipv4Addr,
    pub metric: u32,
}

pub struct RipMessage {
    pub command: u8,
    pub entries: Vec<RipEntry>,
}

impl RipMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.command, 2, 0, 0];
        for e in &self.entries {
            b.extend_from_slice(&2u16.to_be_bytes());
            b.extend_from_slice(&0u16.to_be_bytes());
            b.extend_from_slice(&e.dest.network().octets());
            b.extend_from_slice(&e.dest.netmask().octets());
            b.extend_from_slice(&e.next_hop.octets());
            b.extend_from_slice(&e.metric.to_be_bytes());
        }
        b
    }

    pub fn decode(b: &[u8]) -> Result<RipMessage, String> {
        if b.len() < 4 || b[1] != 2 {
            return Err("not a RIPv2 message".into());
        }
        let mut entries = Vec::new();
        for e in b[4..].as_chunks::<20>().0 {
            let afi = u16::from_be_bytes([e[0], e[1]]);
            if afi != 2 {
                continue;
            }
            let ip = Ipv4Addr::new(e[4], e[5], e[6], e[7]);
            let mask = Ipv4Addr::new(e[8], e[9], e[10], e[11]);
            let dest = Cidr::from_mask(ip, mask).ok_or("non-contiguous mask")?;
            entries.push(RipEntry {
                dest,
                next_hop: Ipv4Addr::new(e[12], e[13], e[14], e[15]),
                metric: u32::from_be_bytes([e[16], e[17], e[18], e[19]]),
            });
        }
        Ok(RipMessage { command: b[0], entries })
    }
}
