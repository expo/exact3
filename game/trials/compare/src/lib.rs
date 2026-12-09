//! Self-benchmark and cost-law workloads for the game engine: hostless [`cubes`],
//! [`forest`], and [`garden`] simulations plus [`frame`] for offscreen drawn cubes
//! across GPU executors (`tests/frame_metal.rs`).

use exact_game_core::data::{DecodeError, Reader, Writer};
use exact_game_core::{
    Capability, Cost, Game, Input, Present, Read, Registration, Settings, ViewTick, World,
};
use std::any::Any;
use std::marker::PhantomData;
use std::time::Instant;

pub mod cubes;
pub mod drive;
pub mod forest;
pub mod frame;
pub mod garden;
pub mod garden_attribution;
pub mod geom;
pub mod stats;

/// What the last tick's game logic took, in nanoseconds: the clock is read around
/// the game's `tick`, never inside it, and nothing simulated reads the value.
#[derive(Default)]
pub struct Stopwatch {
    pub last: u64,
}

impl Capability for Stopwatch {
    fn name(&self) -> &'static str {
        "stopwatch"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        Box::new(())
    }
    fn restore(&mut self, _: &dyn Any) {}
    fn save(&self, _: &mut Writer) {}
    fn load(&mut self, _: &mut Reader) -> Result<(), DecodeError> {
        Ok(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(0)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// A game run as `G` is, with its `tick` timed by a [`Stopwatch`]: what separates
/// the game's logic from the step after it. Only the phase readings run it.
pub struct Timed<G>(PhantomData<G>);

impl<G: Game> Game for Timed<G> {
    type Args = G::Args;
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    fn finalize_description(description: &mut exact_game_core::authoring::Description) {
        G::finalize_description(description)
    }
    fn look_bake() -> Result<
        Option<exact_game_core::authoring::LookBake>,
        exact_game_core::data::refusal::Fragment,
    > {
        G::look_bake()
    }
    fn registration() -> Registration {
        G::registration().capability(None, |_| Box::new(Stopwatch::default()))
    }
    fn setup(w: &mut World, args: &Self::Args) {
        G::setup(w, args)
    }
    fn tick(w: &mut World, input: &Input, args: &Self::Args) {
        let start = Instant::now();
        G::tick(w, input, args);
        let ns = start.elapsed().as_nanos() as u64;
        w.capability_mut::<Stopwatch>().last = ns;
    }
    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        G::present(w, p, settings)
    }
    fn view(w: &Read, v: &mut ViewTick) {
        G::view(w, v)
    }
}
