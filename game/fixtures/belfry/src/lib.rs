#![forbid(unsafe_code)]

pub mod level;
pub mod sim;
pub mod view;

pub use level::game_atlas;
pub use sim::{
    animation_library, bindings, sounds, BelfryArgs, Bell, BellEvent, Climber, OutcomeEvent,
    PhaseState, RunState, BELL_CHIME, BELL_ECHO, CINDER_SNUFF, CLIMBER_HURT, SOOT_CAUGHT,
    SPARK_CAST, SUMMIT_RUNG, TOPIC_BELL, TOPIC_OUTCOME, UPDRAFT_LIFT,
};
pub use view::{add_producers, sprites_producer, tiles_producer};

use exact_game_core::*;
use exact_game_web::{Renderer, WebGame};

pub struct Belfry;

impl Game for Belfry {
    type Args = BelfryArgs;

    fn registration() -> Registration {
        sim::belfry_registration()
    }

    fn setup(world: &mut World, args: &BelfryArgs) {
        sim::belfry_setup(world, args);
    }

    fn tick(world: &mut World, input: &Input, args: &BelfryArgs) {
        sim::belfry_tick(world, input, args);
    }

    fn present(read: &Read, present: &mut Present, settings: &Settings) {
        view::belfry_present(read, present, settings);
    }

    fn view(read: &Read, view: &mut ViewTick) {
        view::belfry_view(read, view);
    }
}

impl WebGame for Belfry {
    fn producers(renderer: &mut Renderer) {
        view::add_producers(renderer);
    }

    fn identity() -> Identity {
        Identity::default()
    }

    fn inspect(sim: &Sim) -> String {
        let w = sim.world();
        let run = w.resource::<RunState>();
        let phase = match run.phase {
            PhaseState::Climbing => "climbing",
            PhaseState::Won => "won",
            PhaseState::LostSoot => "lost_soot",
            PhaseState::LostCinders => "lost_cinders",
        };
        format!(
            "{{\"phase\":\"{phase}\",\"bells\":{},\"hp\":{},\"run\":{},\"layout\":{}}}",
            run.bells_rung, run.hp, run.run_index, run.layout_bits
        )
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(Belfry);
#[cfg(target_arch = "wasm32")]
exact_game_web_sound::export!(sounds());

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub fn window() -> exact_game_native::Options<Belfry> {
    let start = exact_game_native::Start::new(Identity::default(), BelfryArgs::default())
        .seed(11)
        .producers(view::add_producers);
    exact_game_native::Options {
        title: "Belfry",
        start,
        bindings: Some(bindings()),
        size: [960.0, 540.0],
    }
}
