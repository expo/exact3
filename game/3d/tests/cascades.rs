//! Work follows change in a shadowed view (LLP 1183.007 L3, law 2): still
//! solids under a still sun with a still camera write no record and no payload
//! and fit no cascade; moved solids write what they wrote with no shadow; a
//! turned sun rewrites the lights' payload and refits the cascades, and no
//! solid's record. Counts at 1,000 and 8,000 solids; no device.
#![cfg(not(target_arch = "wasm32"))]
use crate::scene;

use exact_game_3d::{Solids, SolidsFault};
use exact_game_core::Settings;
use exact_game_render_core::{
    Changes, Fitted, FrameAt, Pass, Producer, Records, Registrar, Reported, Role, ViewMath,
};
use scene::{draw, prepare_as, shadowed_solids, Args, Shade};
use std::cell::RefCell;
use std::rc::Rc;

/// The producer, shared with the test so it can read what it fitted.
struct Shared(Rc<RefCell<Solids>>);

impl Producer for Shared {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.borrow_mut().register(r)
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.0.borrow_mut().sync(changes, out)
    }
    fn fit(&mut self, at: &FrameAt, out: &mut Fitted<'_>) {
        self.0.borrow_mut().fit(at, out)
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.0.borrow().draw(role, pass)
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.0.borrow().report(view, out)
    }
}

/// What a tick and its two frames cost: records, payloads and bytes the core
/// marked, poses written, cascades fitted, and whether the view settles.
#[derive(Debug, PartialEq)]
struct Cost {
    records: u64,
    payloads: u64,
    uploaded: u64,
    poses: u64,
    fitted: u64,
    settled: bool,
}

/// `count` solids, moving or not, under the shadowed example's sun, turned by
/// `turn` for the measured tick.
fn tick(count: u32, moving: bool, turn: f32, faults: &[SolidsFault]) -> Cost {
    let args = Args { count, moving };
    let mut producer = shadowed_solids();
    for fault in faults {
        producer.inject(*fault);
    }
    let solids = Rc::new(RefCell::new(producer));
    let (mut sim, mut view, mut renderer) = prepare_as::<true>(args, Shared(solids.clone()));
    draw(&sim, &view, &mut renderer, 1.0, true);
    let (before, fitted) = (renderer.counters(), solids.borrow().fitted());
    sim.edit(|w| w.resource_mut::<Shade>().turn = turn);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    draw(&sim, &view, &mut renderer, 0.5, false);
    draw(&sim, &view, &mut renderer, 1.0, false);
    let (after, now) = (renderer.counters(), solids.borrow().fitted());
    Cost {
        records: after.records_written + after.records_removed
            - before.records_written
            - before.records_removed,
        payloads: after.payloads_written - before.payloads_written,
        uploaded: after.bytes_uploaded - before.bytes_uploaded,
        poses: after.poses_written - before.poses_written,
        fitted: now - fitted,
        settled: !renderer.wants_frame(&sim, &view),
    }
}

/// Nothing moves: nothing written, nothing fitted, at both sizes; the view
/// settles.
fn still(faults: &[SolidsFault]) -> Result<(), String> {
    for count in [1_000, 8_000] {
        let cost = tick(count, false, 0.0, faults);
        let quiet = Cost {
            records: 0,
            payloads: 0,
            uploaded: 0,
            poses: 0,
            fitted: 0,
            settled: true,
        };
        if cost != quiet {
            return Err(format!("{count}: {cost:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_still_shadowed_view_writes_and_fits_nothing() {
    still(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_refit_each_frame_is_refused() {
    let refused = still(&[SolidsFault::RefitEachFrame]).unwrap_err();
    eprintln!("seeded: {refused}");
    assert!(refused.contains("fitted: 2"), "{refused}");
}

/// Every solid moving under a still sun: each moved pose and nothing else, as
/// with no shadow; no cascade fitted, since the camera and the sun stand.
#[test]
fn moving_solids_write_their_poses_alone() {
    for count in [1_000, 8_000] {
        let cost = tick(count, true, 0.0, &[]);
        assert_eq!(
            (cost.records, cost.payloads, cost.poses, cost.fitted),
            (0, 0, count as u64 + 7, 0),
            "{count}"
        );
    }
}

/// A turned sun: the lights' payload, once; the cascades fitted once, at the
/// first frame after; no record; at both sizes.
fn turned(faults: &[SolidsFault]) -> Result<(), String> {
    for count in [1_000, 8_000] {
        let cost = tick(count, false, 0.2, faults);
        if (cost.records, cost.payloads, cost.fitted) != (0, 1, 1) {
            return Err(format!("{count}: {cost:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_turned_sun_rewrites_its_payload_and_refits_once() {
    turned(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_materials_rewritten_with_the_sun_are_refused() {
    let refused = turned(&[SolidsFault::RewriteEachSync]).unwrap_err();
    eprintln!("seeded: {refused}");
}
