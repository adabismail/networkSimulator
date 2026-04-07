use std::net::Ipv4Addr;

use crate::net::ipv4::{pseudo_checksum, PROTO_UDP};

pub struct Datagram {
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: Vec<u8>,
}

impl Datagram {
    pub fn encode(&self, src: Ipv4Addr, dst: Ipv4Addr) -> Vec<u8> {
        let len = 8 + self.payload.len();
        let mut b = Vec::with_capacity(len);
        b.extend_from_slice(&self.src_port.to_be_bytes());
        b.extend_from_slice(&self.dst_port.to_be_bytes());
        b.extend_from_slice(&(len as u16).to_be_bytes());
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&self.payload);
        let mut sum = pseudo_checksum(src, dst, PROTO_UDP, &b);
        if sum == 0 {
            sum = 0xffff;
        }
        b[6..8].copy_from_slice(&sum.to_be_bytes());
        b
    }

    pub fn decode(src: Ipv4Addr, dst: Ipv4Addr, b: &[u8]) -> Result<Datagram, String> {
        if b.len() < 8 {
            return Err("truncated UDP header".into());
        }
        let len = u16::from_be_bytes([b[4], b[5]]) as usize;
        if len < 8 || len > b.len() {
            return Err("bad UDP length".into());
        }
        let b = &b[..len];
        if b[6..8] != [0, 0] && pseudo_checksum(src, dst, PROTO_UDP, b) != 0 {
            return Err("UDP checksum mismatch".into());
        }
        Ok(Datagram {
            src_port: u16::from_be_bytes([b[0], b[1]]),
            dst_port: u16::from_be_bytes([b[2], b[3]]),
            payload: b[8..].to_vec(),
        })
    }
}
