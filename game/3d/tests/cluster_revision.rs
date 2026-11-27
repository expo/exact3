//! Device regressions for zero range, view reuse and the spot's near field.
#![cfg(not(target_arch = "wasm32"))]
mod device;
mod grid_scene;
#[path = "grid_scene/record.rs"]
mod record;
use exact_game_core::math::Vec3;
use grid_scene::*;

#[path = "grid_scene/shader.rs"]
mod edit;

const SIZE: [u32; 2] = [33, 33];
fn centre(p: &[u8]) -> u8 {
    p[((SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) * 4) as usize]
}
#[test]
fn positive_zero_positive_range_changes_pixels() {
    let mut s = State::default();
    let (mut sim, mut v, mut r) = prepare(s, SIZE);
    let mut frames = vec![draw(&sim, &v, &mut r, SIZE, true)];
    s.lights[0].range = 0.0;
    sync(&mut sim, &mut v, &mut r, &s);
    frames.push(draw(&sim, &v, &mut r, SIZE, false));
    let lamp_buffer = frames[0]
        .commands
        .iter()
        .find_map(|c| match c {
            exact_gpu_device::Command::CreateBindGroup(_, _, bindings) => {
                bindings.iter().find_map(|b| match b.resource {
                    exact_gpu_device::BindingResource::Buffer(h, _, _) if b.binding == 11 => {
                        Some(h)
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap();
    assert!(!frames[1].commands.iter().any(|c| matches!(c,exact_gpu_device::Command::WriteBuffer {buffer,..} if *buffer==lamp_buffer)), "zero range uploads a light");

    s.lights[0].range = 3.0;
    sync(&mut sim, &mut v, &mut r, &s);
    frames.push(draw(&sim, &v, &mut r, SIZE, false));
    let Some(mut gpu) = device::device() else {
        panic!("device check needs an adapter")
    };
    let p = device::draw(&mut gpu, &frames);
    record::record("range-cycle", &frames, &p);
    assert!(centre(&p[0]) > centre(&p[1]) + 10);
    assert_eq!(p[0], p[2]);
}
#[test]
fn a_reused_view_has_no_old_light() {
    let mut s = State::default();
    let (mut sim, mut v, mut r) = prepare(s, SIZE);
    let first = draw(&sim, &v, &mut r, SIZE, true);
    r.forget(v.id());
    s.count = 0;
    v = view(SIZE);
    sync(&mut sim, &mut v, &mut r, &s);
    let second = draw(&sim, &v, &mut r, SIZE, false);
    let Some(mut gpu) = device::device() else {
        panic!("device check needs an adapter")
    };
    let frames = [first, second];
    let p = device::draw(&mut gpu, &frames);
    record::record("view-reuse", &frames, &p);
    assert!(
        centre(&p[0]) > centre(&p[1]) + 10,
        "reused view retains light: {} -> {}",
        centre(&p[0]),
        centre(&p[1])
    );
}
fn near_spot(spot: bool, outer: f32, distance: f32, seed: bool) -> Vec<u8> {
    let mut s = State {
        wall: -1.0,
        ..State::default()
    };
    s.lights[0].pose.translation = Vec3::new(0.0, 0.0, -1.0 + distance);
    s.lights[0].range = 1.0;
    s.lights[0].intensity = 0.0001;
    s.lights[0].spot = spot;
    s.lights[0].cone = [0.3, outer];
    let (sim, v, mut r) = prepare(s, SIZE);
    let mut f = draw(&sim, &v, &mut r, SIZE, true);
    if seed {
        edit::shader(&mut f, |s| {
            s.replace(
                "delta * inverseSqrt(d2)",
                "delta * inverseSqrt(max(d2, 0.0001))",
            )
        });
    }
    let frames = [f];
    let mut pictures = device::draw(
        &mut device::device().expect("device check needs an adapter"),
        &frames,
    );
    if !seed {
        record::record(
            &format!("close-{spot}-{}-{}", outer.to_bits(), distance.to_bits()),
            &frames,
            &pictures,
        );
    }
    pictures.remove(0)
}
#[test]
fn a_close_axial_spot_matches_a_lamp() {
    let lamp = near_spot(false, 0.7, 0.005, false);
    let spot = near_spot(true, 0.7, 0.005, false);
    assert!(centre(&lamp) > 10);
    assert!(
        centre(&lamp).abs_diff(centre(&spot)) <= 2,
        "lamp {} spot {}",
        centre(&lamp),
        centre(&spot)
    );
}
#[test]
fn a_quarter_turn_outer_angle_is_legal() {
    assert!(centre(&near_spot(true, core::f32::consts::FRAC_PI_2, 0.005, false)) > 10);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_clamped_spot_direction_is_refused() {
    let lamp = near_spot(false, 0.7, 0.005, false);
    let spot = near_spot(true, 0.7, 0.005, true);
    assert!(centre(&lamp).abs_diff(centre(&spot)) > 2);
}
#[test]
fn the_light_point_has_no_incident_direction() {
    assert_eq!(centre(&near_spot(true, 0.7, 0.0, false)), 0);
}
#[test]
fn negative_and_nonfinite_ranges_remain_refused() {
    for range in [-1.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        let mut s = State::default();
        s.lights[0].range = range;
        assert!(std::panic::catch_unwind(|| prepare(s, SIZE)).is_err());
    }
}
