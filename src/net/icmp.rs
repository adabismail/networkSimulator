use super::ipv4::checksum;

pub const ECHO_REPLY: u8 = 0;
pub const UNREACHABLE: u8 = 3;
pub const ECHO_REQUEST: u8 = 8;
pub const TIME_EXCEEDED: u8 = 11;

pub struct Icmp {
    pub kind: u8,
    pub code: u8,
    pub id: u16,
    pub seq: u16,
    pub data: Vec<u8>,
}

impl Icmp {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.kind, self.code, 0, 0];
        b.extend_from_slice(&self.id.to_be_bytes());
        b.extend_from_slice(&self.seq.to_be_bytes());
        b.extend_from_slice(&self.data);
        let sum = checksum(&b);
        b[2..4].copy_from_slice(&sum.to_be_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Result<Icmp, String> {
        if b.len() < 8 {
            return Err("truncated ICMP message".into());
        }
        if checksum(b) != 0 {
            return Err("ICMP checksum mismatch".into());
        }
        Ok(Icmp {
            kind: b[0],
            code: b[1],
            id: u16::from_be_bytes([b[4], b[5]]),
            seq: u16::from_be_bytes([b[6], b[7]]),
            data: b[8..].to_vec(),
        })
    }
}
