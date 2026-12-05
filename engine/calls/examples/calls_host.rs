//! Link-check example constructing a calling `CoreEngine`.
use exact_core_engine::DEFAULT_VIEWPORT;
use exact_engine_api::*;
use exact_engine_calls::{AppSources, Calling};
struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).expect("supply hello's plan")).unwrap();
    let viewport = DEFAULT_VIEWPORT;
    let mut e = Calling::<AppSources>::new(&bytes, 7, Box::new(Fixed), viewport).unwrap();
    e.open("/").unwrap();
    println!(
        "{:?} {}",
        e.take_revision().unwrap().unwrap().header,
        e.take_calls().len()
    );
}
