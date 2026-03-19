use std::fmt;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::sim::time::fmt_time;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    Sim,
    Phy,
    Mac,
    Arq,
    Arp,
    Net,
    Icmp,
    Rip,
    Udp,
    Tcp,
    App,
}

const ALL: [Layer; 11] = [
    Layer::Sim,
    Layer::Phy,
    Layer::Mac,
    Layer::Arq,
    Layer::Arp,
    Layer::Net,
    Layer::Icmp,
    Layer::Rip,
    Layer::Udp,
    Layer::Tcp,
    Layer::App,
];

impl Layer {
    fn tag(self) -> &'static str {
        match self {
            Layer::Sim => "SIM",
            Layer::Phy => "PHY",
            Layer::Mac => "MAC",
            Layer::Arq => "ARQ",
            Layer::Arp => "ARP",
            Layer::Net => "IP",
            Layer::Icmp => "ICMP",
            Layer::Rip => "RIP",
            Layer::Udp => "UDP",
            Layer::Tcp => "TCP",
            Layer::App => "APP",
        }
    }

    fn color(self) -> &'static str {
        match self {
            Layer::Sim => "\x1b[1;37m",
            Layer::Phy => "\x1b[90m",
            Layer::Mac => "\x1b[36m",
            Layer::Arq => "\x1b[96m",
            Layer::Arp => "\x1b[33m",
            Layer::Net => "\x1b[32m",
            Layer::Icmp => "\x1b[92m",
            Layer::Rip => "\x1b[93m",
            Layer::Udp => "\x1b[35m",
            Layer::Tcp => "\x1b[94m",
            Layer::App => "\x1b[1;95m",
        }
    }

    fn bit(self) -> u32 {
        1 << self as u32
    }
}

static NOW: AtomicU64 = AtomicU64::new(0);
static MASK: AtomicU32 = AtomicU32::new(u32::MAX);
static COLOR: AtomicBool = AtomicBool::new(false);

pub fn configure(color: bool, layers: Option<&str>) -> Result<(), String> {
    COLOR.store(color && std::io::stdout().is_terminal(), Relaxed);
    let Some(list) = layers else { return Ok(()) };
    let mut mask = Layer::Sim.bit();
    for name in list.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
        let layer = match name.as_str() {
            "dl" | "datalink" => Layer::Mac,
            "net" | "network" => Layer::Net,
            "app" | "application" => Layer::App,
            n => *ALL.iter().find(|l| l.tag().eq_ignore_ascii_case(n)).ok_or_else(|| format!("unknown layer '{n}'"))?,
        };
        mask |= layer.bit();
    }
    MASK.store(mask, Relaxed);
    Ok(())
}

pub fn set_time(t: u64) {
    NOW.store(t, Relaxed);
}

fn stamp() -> String {
    fmt_time(NOW.load(Relaxed))
}

pub fn write(layer: Layer, who: &str, args: fmt::Arguments) {
    if MASK.load(Relaxed) & layer.bit() == 0 {
        return;
    }
    let t = stamp();
    let mut out = std::io::stdout().lock();
    let _ = if COLOR.load(Relaxed) {
        writeln!(out, "\x1b[2m{t}\x1b[0m {}{:<4}\x1b[0m {:<7} {args}", layer.color(), layer.tag(), who)
    } else {
        writeln!(out, "{t} {:<4} {:<7} {args}", layer.tag(), who)
    };
}

pub fn banner(title: &str) {
    let line = "=".repeat(78);
    println!("\n{line}\n  {title}\n{line}");
}

pub fn note(text: &str) {
    let t = stamp();
    if COLOR.load(Relaxed) {
        println!("\x1b[2m{t}\x1b[0m \x1b[1;37m>>> {text}\x1b[0m");
    } else {
        println!("{t} >>> {text}");
    }
}

pub fn block(title: &str, body: &str) {
    let t = stamp();
    let pad = " ".repeat(t.len() + 1);
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{t} SIM  -- {title} --");
    for line in body.lines() {
        let _ = writeln!(out, "{pad}  {line}");
    }
}

macro_rules! log {
    ($layer:ident, $who:expr, $($arg:tt)*) => {
        $crate::log::write($crate::log::Layer::$layer, &$who, format_args!($($arg)*))
    };
}
