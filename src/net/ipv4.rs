use std::fmt;
use std::net::Ipv4Addr;

pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;
pub const DEFAULT_TTL: u8 = 64;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Cidr {
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl Cidr {
    pub fn new(addr: Ipv4Addr, prefix: u8) -> Cidr {
        Cidr { addr, prefix }
    }

    pub fn parse(s: &str) -> Result<Cidr, String> {
        if s == "default" {
            return Ok(Cidr::new(Ipv4Addr::UNSPECIFIED, 0));
        }
        let (ip, len) =
            s.split_once('/').ok_or_else(|| format!("'{s}' has no prefix length (write it as a.b.c.d/n)"))?;
        let addr = ip.parse::<Ipv4Addr>().map_err(|_| format!("'{ip}' is not a valid IPv4 address"))?;
        let prefix = len
            .parse::<u8>()
            .ok()
            .filter(|p| *p <= 32)
            .ok_or_else(|| format!("'/{len}' is not a valid prefix length"))?;
        Ok(Cidr { addr, prefix })
    }

    pub fn from_mask(addr: Ipv4Addr, mask: Ipv4Addr) -> Option<Cidr> {
        let m = u32::from(mask);
        let prefix = m.leading_ones();
        if m.checked_shl(prefix).unwrap_or(0) != 0 {
            return None;
        }
        Some(Cidr::new(addr, prefix as u8))
    }

    pub fn mask(&self) -> u32 {
        if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - self.prefix)
        }
    }

    pub fn netmask(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.mask())
    }

    pub fn network(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) & self.mask())
    }

    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) | !self.mask())
    }

    pub fn net(&self) -> Cidr {
        Cidr::new(self.network(), self.prefix)
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & self.mask() == u32::from(self.addr) & self.mask()
    }

    pub fn check_host(&self) -> Result<(), String> {
        let a = self.addr;
        if a.is_unspecified() || a.is_broadcast() || a.is_multicast() || a.is_loopback() {
            return Err(format!("{a} cannot be given to an interface"));
        }
        if self.prefix > 30 && self.prefix != 31 {
            return Err(format!("/{} leaves no room for hosts", self.prefix));
        }
        if self.prefix < 31 && a == self.network() {
            return Err(format!("{a} is the network address of {}", self.net()));
        }
        if self.prefix < 31 && a == self.broadcast() {
            return Err(format!("{a} is the broadcast address of {}", self.net()));
        }
        Ok(())
    }

    pub fn class(&self) -> char {
        match self.addr.octets()[0] {
            0..=127 => 'A',
            128..=191 => 'B',
            192..=223 => 'C',
            224..=239 => 'D',
            _ => 'E',
        }
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(&format!("{}/{}", self.addr, self.prefix))
    }
}

#[derive(Clone, Debug)]
pub struct Ipv4Packet {
    pub src: Ipv4Addr,
    pub dst: Ipv4Addr,
    pub proto: u8,
    pub ttl: u8,
    pub id: u16,
    pub payload: Vec<u8>,
}

impl Ipv4Packet {
    pub fn new(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: Vec<u8>) -> Ipv4Packet {
        Ipv4Packet { src, dst, proto, ttl: DEFAULT_TTL, id: 0, payload }
    }

    pub fn encode(&self) -> Vec<u8> {
        let total = 20 + self.payload.len();
        let mut b = Vec::with_capacity(total);
        b.push(0x45);
        b.push(0);
        b.extend_from_slice(&(total as u16).to_be_bytes());
        b.extend_from_slice(&self.id.to_be_bytes());
        b.extend_from_slice(&[0x40, 0x00]);
        b.push(self.ttl);
        b.push(self.proto);
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&self.src.octets());
        b.extend_from_slice(&self.dst.octets());
        let sum = checksum(&b);
        b[10..12].copy_from_slice(&sum.to_be_bytes());
        b.extend_from_slice(&self.payload);
        b
    }

    pub fn decode(b: &[u8]) -> Result<Ipv4Packet, String> {
        if b.len() < 20 {
            return Err("truncated header".into());
        }
        if b[0] >> 4 != 4 {
            return Err(format!("version {} is not IPv4", b[0] >> 4));
        }
        let ihl = (b[0] & 0x0f) as usize * 4;
        let total = u16::from_be_bytes([b[2], b[3]]) as usize;
        if ihl < 20 || total < ihl || total > b.len() {
            return Err("bad header or total length".into());
        }
        if checksum(&b[..ihl]) != 0 {
            return Err("header checksum mismatch".into());
        }
        Ok(Ipv4Packet {
            src: Ipv4Addr::new(b[12], b[13], b[14], b[15]),
            dst: Ipv4Addr::new(b[16], b[17], b[18], b[19]),
            proto: b[9],
            ttl: b[8],
            id: u16::from_be_bytes([b[4], b[5]]),
            payload: b[ihl..total].to_vec(),
        })
    }
}

pub fn proto_name(p: u8) -> &'static str {
    match p {
        PROTO_ICMP => "ICMP",
        PROTO_TCP => "TCP",
        PROTO_UDP => "UDP",
        _ => "?",
    }
}

// RFC 1071 internet checksum
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for chunk in data.chunks(2) {
        let word =
            if chunk.len() == 2 { u16::from_be_bytes([chunk[0], chunk[1]]) } else { u16::from_be_bytes([chunk[0], 0]) };
        sum += word as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

pub fn pseudo_checksum(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, segment: &[u8]) -> u16 {
    let mut buf = Vec::with_capacity(12 + segment.len());
    buf.extend_from_slice(&src.octets());
    buf.extend_from_slice(&dst.octets());
    buf.push(0);
    buf.push(proto);
    buf.extend_from_slice(&(segment.len() as u16).to_be_bytes());
    buf.extend_from_slice(segment);
    checksum(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr_math() {
        let c = Cidr::parse("192.168.1.130/25").unwrap();
        assert_eq!(c.network(), Ipv4Addr::new(192, 168, 1, 128));
        assert_eq!(c.broadcast(), Ipv4Addr::new(192, 168, 1, 255));
        assert!(c.contains(Ipv4Addr::new(192, 168, 1, 200)));
        assert!(!c.contains(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(Cidr::parse("10.0.0.0/8").unwrap().check_host().is_err());
        assert!(Cidr::parse("10.0.0.1/33").is_err());
        assert_eq!(Cidr::from_mask(Ipv4Addr::new(10, 0, 0, 0), Ipv4Addr::new(255, 255, 240, 0)).unwrap().prefix, 20);
        assert!(Cidr::from_mask(Ipv4Addr::new(10, 0, 0, 0), Ipv4Addr::new(255, 0, 255, 0)).is_none());
    }

    #[test]
    fn header_round_trip() {
        let p = Ipv4Packet::new(Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::new(10, 0, 0, 2), PROTO_UDP, vec![1, 2, 3]);
        let bytes = p.encode();
        let back = Ipv4Packet::decode(&bytes).unwrap();
        assert_eq!(back.payload, vec![1, 2, 3]);
        let mut bad = bytes.clone();
        bad[8] = 3;
        assert!(Ipv4Packet::decode(&bad).is_err());
    }
}
