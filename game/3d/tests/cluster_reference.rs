//! Incremental uploads must leave exactly the whole-grid result after every event.
#[path = "grid_scene/buffers.rs"]
mod buffers;
mod grid_scene;
#[path = "grid_scene/reference.rs"]
mod reference;
use exact_game_core::math::{Lerp, Quat, Vec3};
use exact_gpu_device::Command;
use grid_scene::*;
const SIZE: [u32; 2] = [32, 32];
#[derive(Clone, Copy, Debug)]
enum Event {
    Move,
    RemoveMove,
    Overflow,
    Camera,
    Turn,
    Lens,
    Forget,
    Rebuild,
}
const EVENTS: [Event; 8] = [
    Event::Move,
    Event::RemoveMove,
    Event::Overflow,
    Event::Camera,
    Event::Turn,
    Event::Lens,
    Event::Forget,
    Event::Rebuild,
];
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(debug_assertions), allow(dead_code))]
enum Seed {
    None,
    Camera,
    Removal,
    Reuse,
}
fn compare(s: &State, v: &exact_game_core::View, storage: &buffers::Storage) -> Result<(), String> {
    let mut at = *s;
    let (now, before) = v.camera().unwrap();
    at.eye = before.unwrap_or(now).pose.lerp(now.pose, 1.0);
    reference::check(&at, storage.get(10), storage.get(11))
}
fn run(events: &[Event], count: u32, seed: Seed) -> Result<(), String> {
    let mut s = State {
        count,
        ..State::default()
    };
    for (i, l) in s.lights[..count as usize].iter_mut().enumerate() {
        l.range = 0.9;
        l.pose.translation = Vec3::new(
            (i % 16) as f32 * 0.13 - 1.0,
            (i / 16) as f32 * 0.03,
            -2.0 - i as f32 * 0.0001,
        );
    }
    let (mut sim, mut v, mut r) = prepare(s, SIZE);
    let mut storage = buffers::Storage::default();
    storage.apply(&draw(&sim, &v, &mut r, SIZE, true));
    compare(&s, &v, &storage)?;
    let mut generation = 1;
    for (step, event) in events.iter().enumerate() {
        match event {
            Event::Move => {
                s.lights[0].pose.translation.x += 0.4;
                s.lights[1].pose.translation.x -= 0.2;
            }
            Event::RemoveMove => {
                s.lights[0].enabled = !s.lights[0].enabled;
                s.lights[1].pose.translation = s.lights[0].pose.translation;
            }
            Event::Overflow => {
                s.lights[(count - 1) as usize].pose.translation.x -= 0.75;
                s.lights[(count - 1) as usize].intensity *= 1.5;
            }
            Event::Camera => {
                s.eye.translation.x += 0.7;
                s.cut = !s.cut;
            }
            Event::Turn => {
                s.eye.rotation = Quat::from_axis_angle(Vec3::Y, 0.4 + step as f32 * 0.003);
            }
            Event::Lens => {
                s.ortho = !s.ortho;
                s.near = if s.near == 0.1 { 0.00001 } else { 0.1 };
            }
            Event::Forget => {
                r.forget(v.id());
                v = view(SIZE);
                s.count = 0;
            }
            Event::Rebuild => {
                generation += 1;
                r.rebuild(generation);
                storage = buffers::Storage::default();
            }
        }
        sync(&mut sim, &mut v, &mut r, &s);
        let mut frame = draw(&sim, &v, &mut r, SIZE, false);
        let omit = matches!(
            (seed, event),
            (Seed::Camera, Event::Camera) | (Seed::Removal, Event::RemoveMove)
        );
        if omit {
            let grid = storage.bound.iter().find(|b| b.0 == 10).unwrap().1;
            frame.commands.retain(|c| !matches!(c,Command::WriteBuffer {buffer,offset,..} if *buffer == grid && *offset >= 160));
        }
        if seed == Seed::Reuse && matches!(event, Event::Forget) {
            // A replacement given the retired buffers sees precisely these bytes.
        } else {
            storage.apply(&frame);
        }
        compare(&s, &v, &storage).map_err(|e| format!("step {step} {event:?}: {e}"))?;
    }
    Ok(())
}
#[test]
fn every_three_event_sequence_matches_the_whole_grid() {
    let mut n = 0;
    for a in EVENTS {
        for b in EVENTS {
            for c in EVENTS {
                run(&[a, b, c], 3, Seed::None).unwrap();
                n += 1;
            }
        }
    }
    eprintln!("whole-grid sequences={n}, checked states={}", n * 4);
}
#[test]
fn fixed_random_sequences_cover_selection_and_overflow() {
    let mut rng = 0x45e3_18a2u32;
    for count in [3, 16, 272] {
        let events: Vec<_> = (0..400)
            .map(|_| {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                EVENTS[(rng >> 24) as usize % 6]
            })
            .collect();
        run(&events, count, Seed::None).unwrap();
    }
    eprintln!("whole-grid random sequences=3, checked states=1203");
}
#[cfg(debug_assertions)]
#[test]
fn stale_camera_removal_and_reused_storage_are_refused() {
    for (event, seed) in [
        (Event::Camera, Seed::Camera),
        (Event::RemoveMove, Seed::Removal),
        (Event::Forget, Seed::Reuse),
    ] {
        let refusal = run(&[event], 3, seed).expect_err("seed must differ");
        assert!(
            refusal.contains("step 0"),
            "seed must reach its mutation: {refusal}"
        );
        eprintln!("{event:?} refused: {refusal}");
    }
}
