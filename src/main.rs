#[macro_use]
mod log;

mod rng;
mod sim;

fn main() {
    let _ = log::configure(true, None);
}
