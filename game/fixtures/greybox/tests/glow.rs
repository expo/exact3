//! The beacon's glow is a track (LLP 1183.008.004): declared once when a beacon is
//! lit, it reruns no scope and writes no look row from then to the end of its
//! rise, at one beacon and at a thousand; and a field saved in the middle of the
//! rise draws, once loaded, the frame the field never saved draws. Each
//! `seeded_` test is a mutation the check beside it refuses.

mod support;

use exact_game_core::{Settings, Sim, Size, Tick, View, ViewId};
use exact_game_greybox::*;
use exact_game_render_core::Renderer;
use exact_gpu_device::{Capabilities, Handle, PresentTarget};
use support::*;

/// The work of each present for 40 ticks after the one that lights every beacon
/// at once: scopes rerun and look rows written.
#[cfg(debug_assertions)]
fn after_the_light(beacons: u16, seeded: Seeded) -> (u64, Vec<(u64, u64)>) {
    let mut sim = field(Args {
        more: beacons - 1,
        seeded,
        ..Args::default()
    });
    let settings = Settings::default();
    sim.step(1);
    sim.present(&settings);
    sim.edit(|w| {
        let now = w.tick();
        w.query::<&mut Beacon>()
            .for_each(|mut beacon| beacon.lit = Some(now));
    });
    sim.step(1);
    sim.reset_counters();
    sim.present(&settings);
    let lighting = sim.counters().scopes_rerun();
    let mut each = Vec::new();
    for _ in 0..40 {
        sim.step(1);
        sim.reset_counters();
        sim.present(&settings);
        let counters = sim.counters();
        each.push((counters.scopes_rerun(), counters.look_rows_written()));
    }
    (lighting, each)
}

/// The bound, stated before the run: the present that lights `n` beacons reruns
/// their `n` scopes; every present after it, through the rise and past its
/// end, reruns none and writes no look row.
#[cfg(debug_assertions)]
#[test]
fn a_glow_reruns_no_scope_through_its_rise_at_one_beacon_and_a_thousand() {
    for n in [1, 1_000] {
        let (lighting, each) = after_the_light(n, Seeded::None);
        assert_eq!(lighting, u64::from(n), "the lighting present at {n}");
        assert!(each.iter().all(|w| *w == (0, 0)), "at {n}: {each:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_glow_declared_again_each_tick_is_refused() {
    let (_, each) = after_the_light(1_000, Seeded::GlowRewritten);
    assert!(each[0].0 >= 1_000, "{:?}", each[0]);
}

/// A frame of `sim` at `phase` from a fresh renderer of the field's producers,
/// after one more tick: its encoded commands.
fn frame(sim: &mut Sim, phase: f32) -> Vec<u8> {
    let mut renderer = Renderer::for_post(Capabilities::default(), 1, 1);
    host::producers(&mut renderer);
    let size = Size {
        width: 160.0,
        height: 120.0,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    renderer.advance(sim, &mut [&mut view], 1, &Settings::default());
    let target = PresentTarget::SharedTexture(Handle::new(0, 1));
    exact_gpu_device::encode(&renderer.frame(sim, &view, phase, target))
}

/// The field lit and fifteen ticks into the rise, and the same field saved
/// there and loaded, with `forget` applied to the loaded one: a frame of each.
fn saved_in_the_rise(forget: fn(&mut Sim)) -> (Vec<u8>, Vec<u8>) {
    let mut straight = field(Args::default());
    axis(&mut straight, [0.0, 1.0]);
    straight.step(90);
    axis(&mut straight, [0.0, 0.0]);
    tap(&mut straight, "act");
    straight.step(14);
    assert_eq!(lit(&straight), Some(90));
    let mut loaded = Sim::load::<Greybox>(&straight.save()).expect("the save loads");
    forget(&mut loaded);
    (frame(&mut straight, 0.5), frame(&mut loaded, 0.5))
}

#[test]
fn a_field_saved_in_the_rise_draws_after_a_load_what_it_drew() {
    let (straight, loaded) = saved_in_the_rise(|_| {});
    assert!(straight == loaded, "the frames differ");
}

/// The cause rewritten as a restore that kept no lit tick would: the beacon lit
/// again at the load.
#[test]
fn seeded_a_load_that_restarts_the_rise_is_refused() {
    let (straight, loaded) = saved_in_the_rise(|sim| {
        sim.edit(|w| {
            let now = w.tick();
            w.query::<&mut Beacon>()
                .for_each(|mut beacon| beacon.lit = Some(now));
        })
    });
    assert!(
        straight != loaded,
        "a rise restarted at the load drew the same"
    );
}

/// The glow's track as the beacon declares it: from none to full over half a
/// second from the tick of the press.
#[test]
fn the_glow_rises_from_the_press_to_full_in_half_a_second() {
    let track = look::glow(Tick(90));
    assert_eq!(track.at(Tick(90), 0.0), [0.0; 3]);
    assert_eq!(track.at(Tick(90 + u64::from(GLOW_TICKS)), 0.0), look::GLOW);
    let half = track.at(Tick(105), 0.0);
    assert_eq!(half, look::GLOW.map(|g| g / 2.0));
}
