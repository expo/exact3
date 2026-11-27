//! Minimal tick and canonical hash used by the physics shipment fixtures.
use exact_game_core::{Game, Identity, Input, Registration, Sim, World};

struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
}
#[no_mangle]
pub extern "C" fn run(ticks: u32) -> u64 {
    let mut sim = Sim::new::<Scene>((), 0, Identity::default()).unwrap();
    sim.step(u64::from(ticks));
    sim.hash()
}
