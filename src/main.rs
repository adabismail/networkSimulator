#[macro_use]
mod log;

mod arq;
mod datalink;
mod net;
mod rng;
mod sim;

fn main() {
    let _ = log::configure(true, None);
}
