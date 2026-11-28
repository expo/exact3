//! `hello_interim` read from `main` to its first acknowledged frame, the engine alive.
#[allow(dead_code)]
#[path = "hello_interim.rs"]
mod hello;
#[path = "launch/report.rs"]
mod report;

fn main() {
    report::launch(hello::open);
}
