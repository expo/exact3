#![allow(dead_code)]
pub mod histories;
pub mod pins;

use exact_game_arena_shooter::{ArenaShooter, Mode};
use exact_game_core::*;
pub fn game(mode: Mode) -> Sim {
    Sim::new::<ArenaShooter>(mode.into(), 7, exact_game_arena_shooter::IDENTITY).unwrap()
}
pub fn event(sim: &mut Sim, kind: InputKind) {
    sim.input(InputEvent {
        at: sim.tick(),
        player: Player(0),
        kind,
    })
    .unwrap();
}
pub fn axis(sim: &mut Sim, name: &str, value: [f32; 2]) {
    event(sim, InputKind::Axis(name.into(), value));
}
pub fn down(sim: &mut Sim, name: &str) {
    event(sim, InputKind::Pressed(name.into()));
}
pub fn up(sim: &mut Sim, name: &str) {
    event(sim, InputKind::Released(name.into()));
}
