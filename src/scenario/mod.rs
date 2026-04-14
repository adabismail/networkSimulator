// Scenario files: the topology, its configuration and a timeline of things
// to do. The format is described in docs/SPEC.md.

mod lexer;

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::str::FromStr;

use lexer::{tokenize, Tok};

use crate::arq::Mode;
use crate::net::ipv4::Cidr;
use crate::phy::LinkCfg;
use crate::sim::time::{parse_dur, Time};
use crate::transport::tcp::ConnOpts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Host,
    Router,
    Switch,
    Bridge,
    Hub,
}

pub struct DeviceDecl {
    pub line: usize,
    pub kind: DeviceKind,
    pub name: String,
    pub ports: usize,
}

pub struct Endpoint {
    pub dev: String,
    pub port: Option<String>,
}

pub struct LinkDecl {
    pub line: usize,
    pub a: Endpoint,
    pub b: Endpoint,
    pub cfg: LinkCfg,
}

pub enum Setup {
    Ip { dev: String, port: Option<String>, cidr: Cidr, gw: Option<Ipv4Addr> },
    Route { dev: String, dest: Cidr, via: Ipv4Addr },
    Rip(String),
    File { dev: String, name: String, data: Vec<u8> },
    Serve { dev: String, service: String, replies: Vec<String> },
}

pub enum Show {
    Arp(String),
    Routes(String),
    Mac(String),
    Domains,
    Topology,
    Stats,
}

pub enum Command {
    Note(String),
    Send { from: String, to: String, text: String },
    Broadcast { from: String, text: String },
    Arq { from: String, to: String, mode: Mode, window: u32, frames: u32, size: usize, lose: Vec<u32> },
    Ping { from: String, dst: Ipv4Addr, count: u16, ttl: u8 },
    Chat { from: String, dst: Ipv4Addr, lines: Vec<String>, opts: ConnOpts },
    Ftp { from: String, dst: Ipv4Addr, put: bool, file: String, opts: ConnOpts },
    Show(Show),
    Link { a: String, b: String, up: bool },
}

pub struct Scenario {
    pub title: String,
    pub devices: Vec<DeviceDecl>,
    pub links: Vec<LinkDecl>,
    pub setup: Vec<(usize, Setup)>,
    pub timeline: Vec<(Time, usize, Command)>,
    pub end: Option<Time>,
}

pub fn parse(src: &str) -> Result<Scenario, String> {
    let mut sc = Scenario {
        title: "untitled scenario".into(),
        devices: Vec::new(),
        links: Vec::new(),
        setup: Vec::new(),
        timeline: Vec::new(),
        end: None,
    };
    for (i, raw) in src.lines().enumerate() {
        let line = i + 1;
        let toks = tokenize(raw).map_err(|e| format!("line {line}: {e}"))?;
        if !toks.is_empty() {
            statement(&mut sc, line, &toks).map_err(|e| format!("line {line}: {e}"))?;
        }
    }
    Ok(sc)
}

type Opts = HashMap<String, String>;

fn split(toks: &[Tok]) -> (Vec<String>, Opts) {
    let mut pos = Vec::new();
    let mut opts = HashMap::new();
    for t in toks {
        match t.text.split_once('=') {
            Some((k, v)) if !t.quoted && !k.is_empty() => {
                opts.insert(k.to_ascii_lowercase(), v.to_string());
            }
            _ => pos.push(t.text.clone()),
        }
    }
    (pos, opts)
}

fn raw_text(toks: &[Tok]) -> String {
    toks.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")
}

fn allow(opts: &Opts, known: &[&str]) -> Result<(), String> {
    match opts.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(format!("unknown option '{k}' (allowed: {})", known.join(", "))),
        None => Ok(()),
    }
}

fn arg<'a>(pos: &'a [String], i: usize, what: &str) -> Result<&'a str, String> {
    pos.get(i).map(String::as_str).ok_or_else(|| format!("missing {what}"))
}

fn dur(s: &str) -> Result<Time, String> {
    parse_dur(s).ok_or_else(|| format!("'{s}' is not a duration (use ns, us, ms or s, e.g. 250us)"))
}

fn ip(s: &str) -> Result<Ipv4Addr, String> {
    s.parse().map_err(|_| format!("'{s}' is not an IPv4 address"))
}

fn num<T: FromStr>(opts: &Opts, key: &str, default: T) -> Result<T, String> {
    match opts.get(key) {
        Some(v) => v.parse().map_err(|_| format!("bad value '{v}' for {key}")),
        None => Ok(default),
    }
}

fn list<T: FromStr>(s: &str) -> Result<Vec<T>, String> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| x.trim().parse().map_err(|_| format!("bad list item '{x}'")))
        .collect()
}

fn rate(s: &str) -> Result<u64, String> {
    let lower = s.to_ascii_lowercase();
    let (num, mul) = match lower.chars().last() {
        Some('k') => (&lower[..lower.len() - 1], 1_000),
        Some('m') => (&lower[..lower.len() - 1], 1_000_000),
        Some('g') => (&lower[..lower.len() - 1], 1_000_000_000),
        _ => (lower.as_str(), 1),
    };
    let v: f64 = num.parse().map_err(|_| format!("'{s}' is not a bit rate (e.g. 10M, 100M, 1G)"))?;
    let bps = (v * mul as f64) as u64;
    if bps == 0 {
        return Err("bandwidth must be above zero".into());
    }
    Ok(bps)
}

fn endpoint(s: &str) -> Endpoint {
    match s.split_once(':') {
        Some((d, p)) => Endpoint { dev: d.to_string(), port: Some(p.to_string()) },
        None => Endpoint { dev: s.to_string(), port: None },
    }
}

fn expand(name: &str) -> Result<Vec<String>, String> {
    let Some((a, b)) = name.split_once("..") else { return Ok(vec![name.to_string()]) };
    let cut = |s: &str| {
        let i = s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        (s[..i].to_string(), s[i..].parse::<u32>().ok())
    };
    let (pa, na) = cut(a);
    let (pb, nb) = cut(b);
    let pb = if pb.is_empty() { pa.clone() } else { pb };
    match (na, nb) {
        (Some(x), Some(y)) if pa == pb && x <= y => Ok((x..=y).map(|n| format!("{pa}{n}")).collect()),
        _ => Err(format!("bad name range '{name}' (write it like PC1..PC5)")),
    }
}

fn sample_text(size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(size + 64);
    let mut n = 1;
    while out.len() < size {
        out.extend_from_slice(format!("line {n:04}: sample data for the file transfer test\n").as_bytes());
        n += 1;
    }
    out.truncate(size);
    out
}

fn conn_opts(opts: &Opts) -> Result<ConnOpts, String> {
    let d = ConnOpts::default();
    Ok(ConnOpts {
        mode: match opts.get("mode") {
            Some(m) => Mode::parse(m).ok_or_else(|| format!("unknown mode '{m}' (sw, gbn or sr)"))?,
            None => d.mode,
        },
        window: num(opts, "window", d.window)?,
        mss: num(opts, "mss", d.mss)?,
        rto: match opts.get("rto") {
            Some(v) => dur(v)?,
            None => d.rto,
        },
        lose: match opts.get("lose") {
            Some(v) => list(v)?,
            None => Vec::new(),
        },
        lose_in: Vec::new(),
    })
}

fn statement(sc: &mut Scenario, line: usize, toks: &[Tok]) -> Result<(), String> {
    let word = toks[0].text.as_str();
    if word == "at" {
        let t = dur(&toks.get(1).ok_or("missing time after 'at'")?.text)?;
        let cmd = command(&toks[2..])?;
        sc.timeline.push((t, line, cmd));
        return Ok(());
    }
    let (pos, opts) = split(&toks[1..]);
    match word {
        "title" => sc.title = raw_text(&toks[1..]),
        "end" => sc.end = Some(dur(arg(&pos, 0, "end time")?)?),
        "host" | "router" | "switch" | "bridge" | "hub" => {
            allow(&opts, &["ports"])?;
            let (kind, default_ports) = match word {
                "host" => (DeviceKind::Host, 1),
                "router" => (DeviceKind::Router, 2),
                "switch" => (DeviceKind::Switch, 8),
                "bridge" => (DeviceKind::Bridge, 2),
                _ => (DeviceKind::Hub, 8),
            };
            if kind == DeviceKind::Host && opts.contains_key("ports") {
                return Err("hosts have exactly one interface".into());
            }
            let ports = num(&opts, "ports", default_ports)?;
            if ports == 0 || ports > 64 {
                return Err(format!("{ports} ports is not sensible"));
            }
            if pos.is_empty() {
                return Err(format!("{word} needs at least one name"));
            }
            for name in &pos {
                for n in expand(name)? {
                    sc.devices.push(DeviceDecl { line, kind, name: n, ports });
                }
            }
        }
        "link" => {
            allow(&opts, &["delay", "bw", "duplex", "drop", "loss"])?;
            let a = endpoint(arg(&pos, 0, "first end of the link")?);
            let b = endpoint(arg(&pos, 1, "second end of the link")?);
            let mut cfg = LinkCfg::default();
            if let Some(v) = opts.get("delay") {
                cfg.delay = dur(v)?;
            }
            if let Some(v) = opts.get("bw") {
                cfg.bandwidth = rate(v)?;
            }
            if let Some(v) = opts.get("duplex") {
                cfg.half_duplex = match v.as_str() {
                    "half" => true,
                    "full" => false,
                    _ => return Err(format!("duplex is half or full, not '{v}'")),
                };
            }
            if let Some(v) = opts.get("drop") {
                cfg.drop = list(v)?;
            }
            if let Some(v) = opts.get("loss") {
                cfg.loss = v
                    .parse::<f64>()
                    .ok()
                    .filter(|p| (0.0..=1.0).contains(p))
                    .ok_or_else(|| format!("loss must be between 0 and 1, not '{v}'"))?;
            }
            sc.links.push(LinkDecl { line, a, b, cfg });
        }
        "ip" => {
            let ep = endpoint(arg(&pos, 0, "device")?);
            let cidr = Cidr::parse(arg(&pos, 1, "address")?)?;
            let gw = match pos.get(2).map(String::as_str) {
                Some("gw") | Some("gateway") => Some(ip(arg(&pos, 3, "gateway address")?)?),
                Some(x) => return Err(format!("unexpected '{x}', expected 'gw'")),
                None => None,
            };
            sc.setup.push((line, Setup::Ip { dev: ep.dev, port: ep.port, cidr, gw }));
        }
        "route" => {
            let dev = arg(&pos, 0, "router")?.to_string();
            let dest = Cidr::parse(arg(&pos, 1, "destination network")?)?;
            if pos.get(2).map(String::as_str) != Some("via") {
                return Err("expected: route DEVICE NETWORK/LEN via NEXT-HOP".into());
            }
            let via = ip(arg(&pos, 3, "next hop")?)?;
            sc.setup.push((line, Setup::Route { dev, dest, via }));
        }
        "rip" => {
            if pos.is_empty() {
                return Err("rip needs at least one router".into());
            }
            for name in &pos {
                for n in expand(name)? {
                    sc.setup.push((line, Setup::Rip(n)));
                }
            }
        }
        "file" => {
            allow(&opts, &["size"])?;
            let dev = arg(&pos, 0, "device")?.to_string();
            let name = arg(&pos, 1, "file name")?.to_string();
            let data = match opts.get("size") {
                Some(_) => sample_text(num(&opts, "size", 0usize)?),
                None => arg(&pos, 2, "file contents or size=N")?.as_bytes().to_vec(),
            };
            sc.setup.push((line, Setup::File { dev, name, data }));
        }
        "serve" => {
            allow(&opts, &["replies"])?;
            let dev = arg(&pos, 0, "device")?.to_string();
            let service = arg(&pos, 1, "service (chat or ftp)")?.to_string();
            let replies = opts
                .get("replies")
                .map(|r| r.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default();
            sc.setup.push((line, Setup::Serve { dev, service, replies }));
        }
        _ => {
            let cmd = command(toks)?;
            sc.timeline.push((0, line, cmd));
        }
    }
    Ok(())
}

fn command(toks: &[Tok]) -> Result<Command, String> {
    let first = toks.first().ok_or("missing command")?;
    let (pos, opts) = split(&toks[1..]);
    let who = |i: usize, what: &str| arg(&pos, i, what).map(str::to_string);
    let cmd = match first.text.as_str() {
        "note" => Command::Note(raw_text(&toks[1..])),
        "send" => {
            allow(&opts, &[])?;
            Command::Send { from: who(0, "sender")?, to: who(1, "receiver")?, text: who(2, "message")? }
        }
        "broadcast" => {
            allow(&opts, &[])?;
            Command::Broadcast { from: who(0, "sender")?, text: who(1, "message")? }
        }
        "arq" => {
            allow(&opts, &["mode", "window", "frames", "size", "lose"])?;
            let mode = match opts.get("mode") {
                Some(m) => Mode::parse(m).ok_or_else(|| format!("unknown mode '{m}' (sw, gbn or sr)"))?,
                None => Mode::GoBackN,
            };
            Command::Arq {
                from: who(0, "sender")?,
                to: who(1, "receiver")?,
                mode,
                window: num(&opts, "window", 4)?,
                frames: num(&opts, "frames", 8)?,
                size: num(&opts, "size", 24)?,
                lose: match opts.get("lose") {
                    Some(v) => list(v)?,
                    None => Vec::new(),
                },
            }
        }
        "ping" => {
            allow(&opts, &["count", "ttl"])?;
            Command::Ping {
                from: who(0, "source host")?,
                dst: ip(arg(&pos, 1, "destination address")?)?,
                count: num(&opts, "count", 3)?,
                ttl: num(&opts, "ttl", 64)?,
            }
        }
        "chat" => {
            allow(&opts, &["mode", "window", "mss", "rto", "lose"])?;
            let lines = pos.iter().skip(2).cloned().collect::<Vec<_>>();
            if lines.is_empty() {
                return Err("chat needs at least one message".into());
            }
            Command::Chat {
                from: who(0, "client")?,
                dst: ip(arg(&pos, 1, "server address")?)?,
                lines,
                opts: conn_opts(&opts)?,
            }
        }
        "ftp" => {
            allow(&opts, &["mode", "window", "mss", "rto", "lose"])?;
            let put = match arg(&pos, 2, "get or put")? {
                "get" => false,
                "put" => true,
                x => return Err(format!("ftp can get or put, not '{x}'")),
            };
            // lose= always targets the direction that carries the file
            let mut opts = conn_opts(&opts)?;
            if !put {
                opts.lose_in = std::mem::take(&mut opts.lose);
            }
            Command::Ftp {
                from: who(0, "client")?,
                dst: ip(arg(&pos, 1, "server address")?)?,
                put,
                file: who(3, "file name")?,
                opts,
            }
        }
        "show" => Command::Show(match arg(&pos, 0, "what to show")? {
            "arp" => Show::Arp(who(1, "device")?),
            "routes" => Show::Routes(who(1, "device")?),
            "mac" => Show::Mac(who(1, "switch or bridge")?),
            "domains" => Show::Domains,
            "topology" => Show::Topology,
            "stats" => Show::Stats,
            x => return Err(format!("cannot show '{x}' (arp, routes, mac, domains, topology, stats)")),
        }),
        "linkdown" | "linkup" => {
            Command::Link { a: who(0, "device")?, b: who(1, "device")?, up: first.text == "linkup" }
        }
        other => return Err(format!("unknown statement '{other}'")),
    };
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_small_file() {
        let sc = parse(
            "title demo\nhost PC1..PC3\nhub H1 ports=4\nlink PC1 H1 delay=5us drop=2\nip PC1 10.0.0.1/24 gw 10.0.0.254\nat 1ms send PC1 PC2 \"hi\"\nshow domains\n",
        )
        .unwrap();
        assert_eq!(sc.devices.len(), 4);
        assert_eq!(sc.links[0].cfg.drop, vec![2]);
        assert_eq!(sc.timeline.len(), 2);
        assert_eq!(sc.timeline[0].0, 1_000_000);
    }

    #[test]
    fn reports_bad_lines() {
        let Err(err) = parse("host A\nlink A B speed=9\n") else { panic!("should fail") };
        assert!(err.starts_with("line 2:"), "{err}");
        assert!(parse("ip PC1 300.1.1.1/24").is_err());
        assert_eq!(expand("R1..R3").unwrap(), ["R1", "R2", "R3"]);
    }
}
