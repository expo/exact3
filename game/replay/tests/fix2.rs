use super::acceptance::*;
use super::*;
use exact_game_core::{Delivery, Identity, InputKind, Policy, Tick};

#[test]
fn branching_restore_records_the_checkpoint_inputs() {
    let mut s = ordered();
    s.hold_confirmation();
    let mut r = Recorder::start(&s, 1).unwrap();
    let empty = s.checkpoint();
    let press = event(0, 0, InputKind::Pressed("jump".into()));
    s.input(press.clone()).unwrap();
    let pressed = s.checkpoint();
    s.restore(&empty).unwrap();
    s.input(event(0, 0, InputKind::Released("jump".into())))
        .unwrap();
    let released = s.checkpoint();
    s.restore(&pressed).unwrap();
    assert_eq!(s.inputs_queued(0).unwrap()[0].1, press);
    s.restore(&released).unwrap();
    s.restore(&pressed).unwrap();
    s.step(1);
    s.confirm(Tick(0)).unwrap();
    r.observe(&s).unwrap();
    let mut replay = Replay::open::<Ordered>(&r.finish().unwrap(), Identity::default()).unwrap();
    replay.step_to(Tick(1)).unwrap();
    assert_eq!(replay.sim().hash(), s.hash());
}

#[test]
fn idle_logging_retains_no_admitted_events() {
    for n in [125_000, 1_000_000] {
        let mut s = exact_game_core::Sim::new::<Quiet>(1, 9, Identity::default()).unwrap();
        for t in 0..n {
            s.input(event(t, 0, InputKind::Released("jump".into())))
                .unwrap();
            s.step(1);
        }
        assert!(
            s.inputs_queued(0).unwrap().is_empty(),
            "retained after {n} ticks"
        );
    }
}

#[test]
fn empty_ticks_have_no_wire_record_and_checkpoints_default_off() {
    let mut s = ordered();
    let mut r = Recorder::start(&s, 8).unwrap();
    for _ in 0..600 {
        s.step(1);
        r.observe(&s).unwrap();
    }
    let c = r.finish().unwrap();
    assert!(c.checkpoints.is_empty());
    let ticks = c.parts().iter().filter(|p| p.tag == 20).count();
    assert_eq!(ticks, 600 / c.header.hash_every as usize);
}

#[test]
fn incompatible_chain_cadence_is_refused() {
    let record = |interval| {
        let mut s = ordered();
        let mut r = Recorder::start(&s, interval).unwrap();
        for _ in 0..16 {
            s.step(1);
            r.observe(&s).unwrap();
        }
        r.finish().unwrap()
    };
    let e = first_divergence::<Ordered>(&record(1), &record(8), Identity::default()).unwrap_err();
    assert!(e.to_string().contains("interval"));
    for field in ["interval", "version"] {
        for fault in [Fault::None, Fault::IgnoreCadence] {
            let a = record(1);
            let mut b = record(if field == "interval" { 8 } else { 1 });
            if field == "version" {
                b.header.chain_version += 1;
            }
            let mut a = Replay::open::<Ordered>(&a, Identity::default()).unwrap();
            let mut b = Replay::open::<Ordered>(&b, Identity::default()).unwrap();
            a.fault = fault;
            let refused = crate::search::search(&mut a, &mut b)
                .is_err_and(|e| e.to_string().contains(field) && e.to_string().contains("differs"));
            assert_eq!(refused, fault == Fault::None);
        }
    }
}

#[test]
fn recorder_restarts_a_cursor_invalidated_by_restore() {
    for fault in [Fault::None, Fault::StaleCursor] {
        let mut s = ordered();
        s.hold_confirmation();
        let mut r = Recorder::start(&s, 1).unwrap();
        r.fault = fault;
        s.input(event(0, 0, InputKind::Pressed("jump".into())))
            .unwrap();
        let good = s.checkpoint();
        s.input(event(0, 0, InputKind::Released("jump".into())))
            .unwrap();
        r.seen = s.input_cursor();
        s.restore(&good).unwrap();
        s.step(1);
        s.confirm(Tick(0)).unwrap();
        assert_eq!(r.observe(&s).is_ok(), fault == Fault::None);
        if fault == Fault::None {
            let mut replay =
                Replay::open::<Ordered>(&r.finish().unwrap(), Identity::default()).unwrap();
            replay.step_to(Tick(1)).unwrap();
            assert_eq!(replay.sim().hash(), s.hash());
        }
    }
}

#[test]
fn rejected_hash_stays_rejected_and_cannot_deliver() {
    let mut c = quiet(4, None, true, 9);
    c.records[0].hash = Some(0);
    c.rechain();
    let mut r = Replay::open::<Quiet>(&c, Identity::default()).unwrap();
    let e = r.step_to(Tick(1)).unwrap_err();
    assert_eq!(r.step_to(Tick(1)).unwrap_err(), e);
    let mut d = Delivery::new(r.sim().lifetime());
    assert_eq!(r.deliver(&mut d, Policy::Live).unwrap_err(), e);
    r.seek(Tick(0)).unwrap();
    let mut fresh = Delivery::new(r.sim().lifetime());
    assert!(r.deliver(&mut fresh, Policy::Live).unwrap().is_empty());
    assert_eq!(r.step_to(Tick(1)).unwrap_err(), e);
}

#[test]
fn seeded_boundary_panic_reports_the_tick_that_was_running() {
    use exact_game_core::{Game, Input, Registration, World};
    use exact_game_drift::interactive::Held;

    struct BoundaryPanic;
    impl Game for BoundaryPanic {
        type Args = u32;
        fn registration() -> Registration {
            Quiet::registration().capability_with_boundary(
                None,
                |_| Box::<Held>::default(),
                |_, world| assert_ne!(world.tick(), Tick(3), "seeded boundary panic"),
            )
        }
        fn setup(_: &mut World, _: &u32) {}
        fn tick(_: &mut World, _: &Input, _: &u32) {}
    }

    let capsule = quiet(4, None, true, 9);
    let mut replay = Replay::open::<BoundaryPanic>(&capsule, Identity::default()).unwrap();
    let error = replay.step_to(Tick(4)).unwrap_err();
    assert_eq!(error.code(), "E0980");
    assert!(error.to_string().contains("at tick 2"), "{error}");
    assert_eq!(replay.sim().tick(), Tick(2));
}

#[test]
fn caught_panic_replaces_the_poisoned_simulation() {
    let c = quiet(4, Some(2), true, 9);
    let mut r = Replay::open::<Panics>(&c, Identity::default()).unwrap();
    let e = r.step_to(Tick(4)).unwrap_err();
    let _ = r.sim().hash();
    let mut d = Delivery::new(r.sim().lifetime());
    assert_eq!(r.deliver(&mut d, Policy::Live).unwrap_err(), e);
    assert_eq!(r.step_to(Tick(4)).unwrap_err(), e);
}

fn persistent_failure(fault: Fault, panic: bool) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut c = quiet(4, panic.then_some(2), true, 9);
        if !panic {
            c.records[0].hash = Some(0);
            c.rechain();
        }
        let mut r = if panic {
            Replay::open::<Panics>(&c, Identity::default())
        } else {
            Replay::open::<Quiet>(&c, Identity::default())
        }
        .unwrap();
        r.fault = fault;
        let refusal = r.step_to(Tick(4)).unwrap_err();
        let _ = r.sim().hash();
        assert_eq!(r.step_to(Tick(4)).unwrap_err(), refusal);
        let mut d = Delivery::new(r.sim().lifetime());
        assert_eq!(r.deliver(&mut d, Policy::Live).unwrap_err(), refusal);
        assert_eq!(r.take_over().err().unwrap(), refusal);
    }))
    .is_ok()
}
#[test]
fn persistent_failure_seeds_are_refused() {
    for panic in [false, true] {
        assert!(persistent_failure(Fault::None, panic));
    }
    assert!(!persistent_failure(Fault::ForgetFailure, false));
    assert!(!persistent_failure(Fault::KeepPoison, true));
}

fn sparse(fault: Fault) -> bool {
    let mut s = ordered();
    let mut r = Recorder::start(&s, 8).unwrap();
    r.fault = fault;
    for _ in 0..600 {
        s.step(1);
        r.observe(&s).unwrap();
    }
    let c = r.finish().unwrap();
    c.checkpoints.is_empty()
        && c.parts().iter().filter(|p| p.tag == 20).count() == 75
        && c.parts().iter().filter(|p| p.tag == 25).count() == 75
}
#[test]
fn sparse_and_optional_checkpoint_seeds_are_refused() {
    assert!(sparse(Fault::None));
    for f in [Fault::DenseTicks, Fault::AlwaysCheckpoint] {
        assert!(!sparse(f), "{f:?} escaped");
    }
}

#[test]
fn search_counts_the_fold_and_refuses_excess() {
    for n in [2_000, 16_000] {
        let (a, _) = scripted(n, None, Fault::None);
        let (b, _) = scripted(n, Some(7), Fault::None);
        for fault in [Fault::None, Fault::ExcessFold] {
            let mut a = Replay::open::<exact_game_drift::Drift>(&a, Identity::default()).unwrap();
            let mut b = Replay::open::<exact_game_drift::Drift>(&b, Identity::default()).unwrap();
            a.fault = fault;
            b.fault = fault;
            let d = crate::search::search(&mut a, &mut b).unwrap().unwrap();
            assert_eq!(d.tick, Tick(7));
            assert_eq!(d.ticks_folded <= 16, fault == Fault::None);
        }
    }
}

#[test]
fn seeded_changed_frames_compare_each_shared_ordinal_once() {
    let frame = |ordinal: u64, action: &str| {
        let player = (ordinal % 2) as u8;
        Frame::Player {
            tick: Tick(0),
            ordinal,
            player: exact_game_core::Player(player),
            events: vec![event(0, player, InputKind::Released(action.into()))],
        }
    };
    let left: Vec<_> = (0..256).map(|i| frame(i, "common")).collect();
    let mut right = left.clone();
    right[255] = frame(255, "changed");
    right.remove(23);
    right.push(frame(300, "extra"));
    let mut comparisons = 0;
    let (a, b) = crate::search::changed_frames(left, right, |a, b| {
        comparisons += 1;
        a == b
    });
    assert_eq!(comparisons, 255);
    assert_eq!(a, [frame(23, "common"), frame(255, "common")]);
    assert_eq!(b, [frame(255, "changed"), frame(300, "extra")]);
}

#[test]
fn every_frame_carries_target_stamped_events() {
    let f = Frame::Messages {
        ordinal: 22,
        tick: Tick(3),
        events: vec![event(7, 0, InputKind::Pressed("jump".into()))],
    };
    assert_eq!(f.events()[0].at, Tick(7));
    assert!(f.validate().unwrap_err().to_string().contains("messages"));
    assert!(Frame::Messages {
        ordinal: 22,
        tick: Tick(3),
        events: vec![]
    }
    .validate()
    .unwrap_err()
    .to_string()
    .contains("messages"));
    let c = quiet(8, None, true, 9);
    let mut parts = c.parts();
    let shapes = parts.iter_mut().find(|p| p.tag == 3).unwrap();
    // Names are carried by the header, independently of Rust's variant names.
    shapes.bytes = shapes
        .bytes
        .windows(5)
        .position(|b| b == b"press")
        .map(|_| shapes.bytes.clone())
        .expect("input names in the header");
}

#[test]
fn a_short_final_interval_is_folded_and_checkpoints_are_validated() {
    let record = |change| {
        let mut s = ordered();
        let mut r = Recorder::start(&s, 8).unwrap();
        r.checkpoints_every(8);
        for t in 0..19 {
            if change == Some(t) {
                s.input(event(t, 0, InputKind::Pressed("jump".into())))
                    .unwrap();
            }
            s.step(1);
            r.observe(&s).unwrap();
        }
        r.finish().unwrap()
    };
    let a = record(None);
    let b = record(Some(17));
    let d = first_divergence::<Ordered>(&a, &b, Identity::default())
        .unwrap()
        .unwrap();
    assert_eq!((d.tick, d.ticks_folded), (Tick(17), 4));
    let mut corrupt = a.clone();
    corrupt.records[0].hash = Some(0);
    corrupt.rechain();
    let mut replay = Replay::open::<Ordered>(&corrupt, Identity::default()).unwrap();
    let refusal = replay.step_to(Tick(8)).unwrap_err();
    let mut delivery = Delivery::new(replay.sim().lifetime());
    assert_eq!(
        replay.deliver(&mut delivery, Policy::Live).unwrap_err(),
        refusal
    );
    assert!(replay
        .seek(Tick(8))
        .unwrap_err()
        .to_string()
        .contains("checkpoint hash"));
    assert_eq!(
        replay.deliver(&mut delivery, Policy::Live).unwrap_err(),
        refusal
    );
    replay.seek(Tick(0)).unwrap();
    let mut fresh = Delivery::new(replay.sim().lifetime());
    assert!(replay.deliver(&mut fresh, Policy::Live).unwrap().is_empty());
    let mut chain = a.clone();
    chain.records[0].chain ^= 1;
    assert!(Capsule::decode(&chain.encode())
        .unwrap_err()
        .to_string()
        .contains("chain differs"));
}

#[cfg(debug_assertions)]
fn retained_law(n: u64, fault: Fault) -> Result<(), String> {
    let mut a = Rollback::recording(ordered(), 8, 8).unwrap();
    let mut b = Rollback::recording(ordered(), 8, 8).unwrap();
    a.fault = fault;
    b.fault = fault;
    let (mut da, mut db) = (
        Delivery::new(a.sim().lifetime()),
        Delivery::new(b.sim().lifetime()),
    );
    let bytes =
        8 + exact_game_core::data::encode(&event(0, 0, InputKind::Pressed("jump".into()))).len();
    let mut peak = (0, 0);
    let elapsed = std::time::Instant::now();
    for t in 0..n {
        let f = player(t, 0, vec![InputKind::Pressed("jump".into())]);
        a.advance([f.clone()]).map_err(|e| e.to_string())?;
        b.advance([]).map_err(|e| e.to_string())?;
        assert!(b.deliver(&mut db, Policy::Live).unwrap().is_empty());
        b.receive(f).map_err(|e| e.to_string())?;
        for p in [&a, &b] {
            let usage = p.log_usage();
            peak = (peak.0.max(usage.0), peak.1.max(usage.1));
            if usage.0 > 2 || usage.1 > 2 * bytes {
                return Err(format!("retained law exceeded: {usage:?}"));
            }
        }
        a.confirm(Tick(t)).unwrap();
        b.confirm(Tick(t)).unwrap();
        if a.log_usage() != (0, 0) || b.log_usage() != (0, 0) {
            return Err("confirmed log retained".into());
        }
        assert_eq!(a.sim().hash(), b.sim().hash());
        assert_eq!(
            a.deliver(&mut da, Policy::Live).unwrap(),
            b.deliver(&mut db, Policy::Live).unwrap()
        );
    }
    let expected_hash = a.sim().hash();
    let ac = a.into_capsule().unwrap();
    let bc = b.into_capsule().unwrap();
    if ac.records != bc.records {
        return Err("confirmed recordings differ".into());
    }
    let mut replay = Replay::open::<Ordered>(&ac, Identity::default()).unwrap();
    let mut delivery = Delivery::new(replay.sim().lifetime());
    for t in (8..=n).step_by(8) {
        replay.step_to(Tick(t)).unwrap();
        replay.deliver(&mut delivery, Policy::Live).unwrap();
    }
    assert_eq!(replay.sim().hash(), expected_hash);
    eprintln!(
        "LOG n={n} peak_events={} peak_bytes={} confirmed=0/0 elapsed_us={}",
        peak.0,
        peak.1,
        elapsed.elapsed().as_micros()
    );
    Ok(())
}
#[cfg(debug_assertions)]
#[test]
fn confirmed_log_is_bounded_at_two_lengths_and_excess_is_refused() {
    for n in [1_000, 16_000] {
        retained_law(n, Fault::None).unwrap();
    }
    assert!(retained_law(1_000, Fault::KeepLog).is_err());
    assert!(retained_law(1_000, Fault::RecordSpeculative).is_err());
}

#[test]
fn capsule_sizes_with_optional_saves() {
    let (with, _) = scripted(600, None, Fault::None);
    let mut without = with.clone();
    without.checkpoints.clear();
    without.header.checkpoint_every = 0;
    assert_eq!(without.records.len(), 78);
    eprintln!(
        "CAPSULE off_binary={} off_text={} on_binary={} on_text={} prior=4531,53360",
        without.encode().len(),
        without.to_text().unwrap().len(),
        with.encode().len(),
        with.to_text().unwrap().len()
    );
    assert_eq!(
        Capsule::from_text(&without.to_text().unwrap())
            .unwrap()
            .encode(),
        without.encode()
    );
}

#[test]
fn text_uses_header_names_for_all_event_shapes() {
    let mut s = ordered();
    let mut r = Recorder::start(&s, 8).unwrap();
    for t in 0..4 {
        for f in frames(t) {
            for e in f.events() {
                s.input(e.clone()).unwrap();
            }
        }
        s.step(1);
        r.observe(&s).unwrap();
    }
    let mut c = r.finish().unwrap();
    let offset = c
        .header
        .input_shapes
        .windows(5)
        .position(|b| b == b"press")
        .unwrap();
    c.header.input_shapes[offset..offset + 5].copy_from_slice(b"touch");
    assert!(c.to_text().unwrap().contains("touch jump"));
    let mut seed = c.clone();
    seed.fault = Fault::IgnoreNames;
    assert!(!seed.to_text().unwrap().contains("touch jump"));
    assert_eq!(
        Capsule::from_text(&c.to_text().unwrap()).unwrap().encode(),
        c.encode()
    );
}
