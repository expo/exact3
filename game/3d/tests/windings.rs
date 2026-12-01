//! A model is drawn in a winding only while some owner draws it in that
//! winding: an owner a move mirrors adds the mirrored winding's draws, and
//! turning it back takes them away again.

use exact_game_3d::SolidsFault;
use exact_game_core::math::Vec3;
use exact_game_core::{Entity, Settings, Transform};
use exact_gpu_device::Command;

use crate::model_scene;

/// The device draws of a frame of the scene.
fn draws(frame: &exact_gpu_device::Frame) -> usize {
    let draw = |c: &&Command| matches!(c, Command::Draw(..) | Command::DrawIndexed(..));
    frame.commands.iter().filter(draw).count()
}

/// Six owners of three models, the first two of model 0, with the sun's
/// cascade: what the draws read as owner 0 is mirrored by a move and turned
/// back, or what fails of what the producer must do.
fn windings(fault: Option<SolidsFault>) -> Result<(), String> {
    let args = model_scene::Args {
        count: 6,
        models: 3,
        shadow: true,
    };
    let (mut sim, mut view, mut r, _) = model_scene::setup_with(args, true, |mut solids| {
        if let Some(fault) = fault {
            solids.inject(fault);
        }
        solids
    });
    let first = Entity {
        index: 0,
        generation: 0,
    };
    let mut scaled = |sim: &mut exact_game_core::Sim, x: f32| {
        sim.edit(|w| w.require_mut::<Transform>(first).0.scale = Vec3::new(x, 1.0, 1.0));
        r.advance(sim, &mut [&mut view], 1, &Settings::default());
        draws(&model_scene::frame(sim, &view, &mut r, false))
    };
    let plain = scaled(&mut sim, 1.0);
    let mirrored = scaled(&mut sim, -1.0);
    let back = scaled(&mut sim, 1.0);
    // Model 0 is opaque: one draw in the scene and one in the cascade a winding.
    if mirrored != plain + 2 {
        return Err(format!("mirrored {mirrored} draws, unmirrored {plain}"));
    }
    if back != plain {
        return Err(format!("turned back {back} draws, unmirrored {plain}"));
    }
    Ok(())
}

#[test]
fn a_winding_is_drawn_only_while_an_owner_draws_in_it() {
    windings(None).unwrap();
}

#[test]
fn seeded_turn_left_uncounted_is_refused() {
    let refused = windings(Some(SolidsFault::TurnsUncounted));
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().starts_with("mirrored"));
    }
}
