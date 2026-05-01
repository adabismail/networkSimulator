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

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(e) = log::configure(true, None) {
        eprintln!("netsim: {e}");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
