#[macro_use]
mod log;

mod app;
mod arq;
mod datalink;
mod devices;
mod net;
mod node;
mod phy;
mod rng;
mod scenario;
mod sim;
mod topology;
mod transport;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: netsim [options] [scenario.net ...]

With no files, every scenario in ./scenarios is run in order.

options:
  --layers LIST   only print these layers, comma separated
                  (phy, mac, arq, arp, ip, icmp, rip, udp, tcp, app)
  --seed N        seed for backoff, sequence numbers and random noise (default 7)
  --no-color      never colour the output
  -h, --help      show this text
";

struct Options {
    files: Vec<PathBuf>,
    layers: Option<String>,
    seed: u64,
    color: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut opts = Options { files: Vec::new(), layers: None, seed: 7, color: true };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--layers" => opts.layers = Some(args.next().ok_or("--layers needs a value")?),
            "--seed" => {
                let v = args.next().ok_or("--seed needs a value")?;
                opts.seed = v.parse().map_err(|_| format!("bad seed '{v}'"))?;
            }
            "--no-color" => opts.color = false,
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => opts.files.push(PathBuf::from(arg)),
        }
    }
    Ok(opts)
}

fn bundled() -> Vec<PathBuf> {
    let local = Path::new("scenarios");
    let dir =
        if local.is_dir() { local.to_path_buf() } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios") };
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(rd) => {
            rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "net")).collect()
        }
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}

fn run(path: &Path, seed: u64) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let scenario = scenario::parse(&text)?;
    let mut sim = sim::Sim::build(scenario, seed)?;
    sim.run()
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("netsim: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = log::configure(opts.color, opts.layers.as_deref()) {
        eprintln!("netsim: {e}");
        return ExitCode::from(2);
    }
    let files = if opts.files.is_empty() { bundled() } else { opts.files };
    if files.is_empty() {
        eprintln!("netsim: no scenario files found");
        return ExitCode::FAILURE;
    }
    let mut failed = false;
    for path in &files {
        if let Err(e) = run(path, opts.seed) {
            eprintln!("{}: {e}", path.display());
            failed = true;
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
