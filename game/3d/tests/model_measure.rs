//! Rigid-model sync and frame readings for interleaved tree comparisons.
use crate::model_scene;
use exact_game_core::{Entity, Settings};
use std::time::{Duration, Instant};

fn median(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values[values.len() / 2]
}

#[test]
#[ignore = "rigid model timing runs hourly"]
fn rigid_models_sync_and_frame() {
    for count in [1000, 8000] {
        let (mut sim, view, mut renderer, _) = model_scene::setup(
            model_scene::Args {
                count,
                models: 3,
                shadow: false,
            },
            true,
        );
        model_scene::frame(&sim, &view, &mut renderer, true);
        let (mut syncs, mut frames) = (Vec::new(), Vec::new());
        for tick in 0..90 {
            sim.edit(|w| {
                for i in (0..count).step_by(100) {
                    w.insert(
                        Entity {
                            index: i,
                            generation: 0,
                        },
                        model_scene::Tint((tick % 2 + 100) as u8),
                    );
                }
            });
            sim.present(&Settings::default());
            let at = Instant::now();
            renderer.sync(&sim, &[&view]);
            syncs.push(at.elapsed());
            let at = Instant::now();
            std::hint::black_box(model_scene::frame(&sim, &view, &mut renderer, false));
            frames.push(at.elapsed());
        }
        println!(
            "cell=rigid, N = {count}, {} changed: sync {:?}, frame {:?};",
            count / 100,
            median(syncs),
            median(frames)
        );
    }
}
