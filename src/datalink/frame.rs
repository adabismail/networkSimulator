use std::fmt;

use super::crc::crc32;
use super::mac::MacAddr;

pub const ETH_IPV4: u16 = 0x0800;
pub const ETH_ARP: u16 = 0x0806;
pub const ETH_RAW: u16 = 0x88b5;
pub const ETH_ARQ: u16 = 0x88b6;

const HEADER: usize = 14;
const MIN_PAYLOAD: usize = 46;
const MIN_FRAME: usize = 64;

pub struct Frame {
    pub dst: MacAddr,
    pub src: MacAddr,
    pub ethertype: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug)]
pub enum FrameError {
    Runt(usize),
    Fcs { carried: u32, computed: u32 },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            FrameError::Runt(n) => write!(f, "runt frame of {n} bytes"),
            FrameError::Fcs { carried, computed } => {
                write!(f, "FCS check failed (frame says {carried:08x}, computed {computed:08x})")
            }
        }
    }
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let body = self.payload.len().max(MIN_PAYLOAD);
        let mut b = Vec::with_capacity(HEADER + body + 4);
        b.extend_from_slice(&self.dst.0);
        b.extend_from_slice(&self.src.0);
        b.extend_from_slice(&self.ethertype.to_be_bytes());
        b.extend_from_slice(&self.payload);
        b.resize(HEADER + body, 0);
        let fcs = crc32(&b);
        b.extend_from_slice(&fcs.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Result<Frame, FrameError> {
        if b.len() < MIN_FRAME {
            return Err(FrameError::Runt(b.len()));
        }
        let (body, tail) = b.split_at(b.len() - 4);
        let carried = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
        let computed = crc32(body);
        if carried != computed {
            return Err(FrameError::Fcs { carried, computed });
        }
        Ok(Frame {
            dst: MacAddr::from_slice(&body[0..6]),
            src: MacAddr::from_slice(&body[6..12]),
            ethertype: u16::from_be_bytes([body[12], body[13]]),
            payload: body[HEADER..].to_vec(),
        })
    }

    pub fn fcs(bytes: &[u8]) -> u32 {
        let n = bytes.len();
        u32::from_le_bytes([bytes[n - 4], bytes[n - 3], bytes[n - 2], bytes[n - 1]])
    }
}

pub fn type_name(t: u16) -> &'static str {
    match t {
        ETH_IPV4 => "IPv4",
        ETH_ARP => "ARP",
        ETH_RAW => "data",
        ETH_ARQ => "ARQ",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_padding() {
        let f =
            Frame { dst: MacAddr::BROADCAST, src: MacAddr::assign(1, 0), ethertype: ETH_RAW, payload: b"hi".to_vec() };
        let bytes = f.encode();
        assert_eq!(bytes.len(), 64);
        let back = Frame::decode(&bytes).unwrap();
        assert_eq!(back.src, f.src);
        assert_eq!(&back.payload[..2], b"hi");
    }

    #[test]
    fn corruption_is_detected() {
        let f =
            Frame { dst: MacAddr::BROADCAST, src: MacAddr::assign(1, 0), ethertype: ETH_RAW, payload: vec![7; 100] };
        let mut bytes = f.encode();
        bytes[40] ^= 0x80;
        assert!(matches!(Frame::decode(&bytes), Err(FrameError::Fcs { .. })));
    }
}
