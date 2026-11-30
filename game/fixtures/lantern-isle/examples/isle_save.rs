//! Write the uninterrupted run's canonical save for comparison with a page.
use exact_game_core::Sim;
use exact_game_lantern_isle::{LanternIsle, IDENTITY};
fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("pass the output save path");
    let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
    for tick in [0, 30, 60] {
        sim.step(tick - sim.tick().0);
        println!("tick {tick} {:016x}", sim.hash());
    }
    let bytes = sim.save();
    let mut h = exact_game_core::data::Hasher::new();
    h.bytes(&bytes);
    println!("save {:016x}, {} bytes", h.finish(), bytes.len());
    std::fs::write(path, bytes).expect("write island save");
}
