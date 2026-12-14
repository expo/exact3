//! The UIKit scene owns a live Drift simulation. A picker reads independent tick-zero maps.
use exact_game_2d::{Region, Sprite};
use exact_game_core::{Game, InputEvent, InputKind, Player, Settings, Sim, Transform};
use exact_game_drift::{interactive, SEED};
use exact_game_session::{Clock, CAP};
use std::ffi::c_void;

type Draw = extern "C" fn(*mut c_void, f32, f32, u16);

fn map(level: u8) -> Sim {
    let args = interactive::Args {
        bodies: if level == 2 { 64 } else { 256 },
        rest: level == 1,
        ..interactive::Args::default()
    };
    let mut sim = Sim::new::<interactive::Drift>(args, SEED, interactive::IDENTITY)
        .expect("the Drift fixture registers");
    sim.present(&Settings::default());
    sim
}

fn copy_picture(sim: &Sim, context: *mut c_void, draw: Draw) {
    for (entity, pose) in sim.world().query::<&Transform>().iter() {
        if let Some(Sprite {
            region: Region::Cell(cell),
            ..
        }) = sim.looks().get::<Sprite>(entity)
        {
            let at = pose.0.translation;
            draw(context, at.x, at.y, *cell);
        }
    }
}

#[no_mangle]
pub extern "C" fn drift_preview(level: u8, context: *mut c_void, draw: Draw) {
    copy_picture(&map(level), context, draw);
}

pub struct Run {
    sim: Sim,
    clock: Clock,
    wants_right: bool,
    held_right: bool,
}

impl Run {
    fn new(level: u8) -> Self {
        Self {
            sim: map(level),
            clock: Clock::live(interactive::Drift::registration().tick_rate(), CAP),
            wants_right: false,
            held_right: false,
        }
    }

    fn frame(&mut self, now: u64) {
        let (ticks, _) = self.clock.due(now);
        if ticks == 0 {
            return;
        }
        self.sync_right();
        self.sim.advance(ticks, &Settings::default());
    }

    fn sync_right(&mut self) {
        if self.wants_right != self.held_right {
            let action = "right".to_owned();
            let kind = if self.wants_right {
                InputKind::Pressed(action)
            } else {
                InputKind::Released(action)
            };
            self.sim
                .input(InputEvent {
                    at: self.sim.tick(),
                    player: Player(0),
                    kind,
                })
                .expect("the input names the next tick");
            self.held_right = self.wants_right;
        }
    }

    fn pause(&mut self) {
        self.clock.suspend();
        self.wants_right = false;
        self.sync_right();
    }
}

#[no_mangle]
pub extern "C" fn drift_open(level: u8) -> *mut Run {
    Box::into_raw(Box::new(Run::new(level)))
}

/// # Safety
/// The scene releases its live handle once, after its last frame and input.
#[no_mangle]
pub unsafe extern "C" fn drift_close(run: *mut Run) {
    drop(unsafe { Box::from_raw(run) });
}

#[no_mangle]
pub extern "C" fn drift_right(run: &mut Run, down: bool) {
    run.wants_right = down;
}

#[no_mangle]
pub extern "C" fn drift_pause(run: &mut Run) {
    run.pause();
}

#[no_mangle]
pub extern "C" fn drift_step(run: &mut Run, now: u64) -> u64 {
    run.frame(now);
    run.sim.tick().0
}

#[no_mangle]
pub extern "C" fn drift_picture(run: &Run, context: *mut c_void, draw: Draw) {
    copy_picture(&run.sim, context, draw);
}

#[cfg(test)]
#[path = "tests/session.rs"]
mod tests;
