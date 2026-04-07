use std::collections::HashSet;

pub const EPHEMERAL_START: u16 = 49152;

pub struct PortTable {
    next: u16,
    used: HashSet<u16>,
}

impl Default for PortTable {
    fn default() -> Self {
        PortTable { next: EPHEMERAL_START, used: HashSet::new() }
    }
}

impl PortTable {
    pub fn bind(&mut self, port: u16) -> bool {
        self.used.insert(port)
    }

    pub fn release(&mut self, port: u16) {
        self.used.remove(&port);
    }

    pub fn ephemeral(&mut self) -> u16 {
        loop {
            let p = self.next;
            self.next = if p == u16::MAX { EPHEMERAL_START } else { p + 1 };
            if self.used.insert(p) {
                return p;
            }
        }
    }
}

pub fn range(port: u16) -> &'static str {
    match port {
        0..=1023 => "well-known",
        1024..=49151 => "registered",
        _ => "ephemeral",
    }
}

pub fn service(port: u16) -> Option<&'static str> {
    match port {
        7 => Some("echo"),
        21 => Some("ftp"),
        22 => Some("ssh"),
        23 => Some("telnet"),
        53 => Some("dns"),
        80 => Some("http"),
        194 => Some("chat"),
        520 => Some("rip"),
        _ => None,
    }
}

pub fn describe(port: u16) -> String {
    match service(port) {
        Some(s) => format!("{s}, {}", range(port)),
        None => range(port).to_string(),
    }
}
