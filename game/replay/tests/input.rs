use crate::{Fault, *};
use exact_game_core::*;

#[derive(Clone, Copy, Default, Data)]
struct Args {
    paused: bool,
}
#[derive(Clone, Copy, Default, Data)]
struct Seen {
    value: u64,
}
components! { resources: [Seen] }
struct Pausing;
impl Game for Pausing {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("paused")
    }
    fn setup(w: &mut World, _: &Args) {
        w.insert_resource(Seen::default());
    }
    fn tick(w: &mut World, input: &Input, _: &Args) {
        let mut value = w.resource::<Seen>().value;
        for message in input.messages() {
            assert_eq!(message.topic, "inbound");
            value = value
                .wrapping_mul(17)
                .wrapping_add(message.value::<u64>().unwrap());
        }
        let p = input.player(Player(0));
        value = value.wrapping_add(u64::from(p.held("held")));
        value = value
            .wrapping_add(1000 * u64::from(p.pressed("paused") || p.pressed_within("paused", 60)));
        w.resource_mut::<Seen>().value = value;
        w.emit("value", value);
    }
}
fn sim() -> Sim {
    Sim::new::<Pausing>(Args::default(), 19, Identity::default()).unwrap()
}
fn event(s: &mut Sim, kind: InputKind) {
    s.input(InputEvent {
        at: s.tick(),
        player: Player(0),
        kind,
    })
    .unwrap();
}
fn check(fault: Fault) -> Result<(), String> {
    let mut live = sim();
    let mut recorder = Recorder::start(&live, 1).unwrap();
    recorder.fault = fault;
    let mut hashes = vec![live.hash()];
    for tick in 0..12 {
        if tick == 1 {
            event(&mut live, InputKind::Pressed("held".into()));
        }
        if tick == 3 {
            live.set_args(Args { paused: true });
            let paused = live.hash();
            for _ in 0..300 {
                live.advance(10, &Settings::default());
            }
            assert_eq!((live.tick(), live.hash()), (Tick(3), paused));
            live.send("inbound", 7u64).unwrap();
            live.send("inbound", 11u64).unwrap();
            event(&mut live, InputKind::Released("held".into()));
            event(&mut live, InputKind::Pressed("paused".into()));
            assert!(live.is_paused());
            live.set_args(Args { paused: false });
            let queued = live.inputs_queued(0).unwrap();
            assert_eq!(queued.len(), 6);
            assert!(queued
                .iter()
                .all(|(at, e)| *at == Tick(3) && e.at == Tick(3)));
        }
        if tick == 7 {
            live.send("inbound", 13u64).unwrap();
        }
        live.step(1);
        recorder.observe(&live).map_err(|e| e.to_string())?;
        hashes.push(live.hash());
    }
    assert_eq!(live.world().resource::<Seen>().value, 12_049);
    let capsule = recorder.finish().unwrap();
    let text = capsule.to_text().unwrap();
    let capsule = Capsule::from_text(&text).map_err(|e| e.to_string())?;
    let capsule = Capsule::decode(&capsule.encode()).map_err(|e| e.to_string())?;
    let mut replay =
        Replay::open::<Pausing>(&capsule, Identity::default()).map_err(|e| e.to_string())?;
    let mut late = Rollback::recording(sim(), 8, 1).unwrap();
    for tick in 0..12 {
        replay.step_to(Tick(tick + 1)).map_err(|e| e.to_string())?;
        assert_eq!(replay.sim().hash(), hashes[tick as usize + 1]);
        late.advance([]).map_err(|e| e.to_string())?;
        for frame in capsule.record(Tick(tick)).frames.into_iter().rev() {
            late.receive(frame).map_err(|e| e.to_string())?;
        }
        late.confirm(Tick(tick)).map_err(|e| e.to_string())?;
        assert_eq!(
            late.sim().hash(),
            hashes[tick as usize + 1],
            "confirmed {tick}"
        );
    }
    if !text.contains("messages inbound") {
        return Err("message events missing from text".into());
    }
    assert_eq!(late.into_capsule().unwrap().encode(), capsule.encode());
    Ok(())
}
#[test]
fn messages_pause_resume_replay_and_late_frames_agree() {
    check(Fault::None).unwrap();
}
#[test]
fn seeded_missing_messages_is_refused() {
    let error = check(Fault::DropMessages).expect_err("missing message frame escaped");
    assert!(error.contains("replay hash"), "{error}");
    eprintln!("DropMessages refused: {error}");
}

fn pause_frame(queued: u64, target: u64, paused: bool) -> Frame {
    Frame::Arguments {
        ordinal: 21,
        tick: Tick(queued),
        events: vec![InputEvent {
            at: Tick(target),
            player: Player(0),
            kind: InputKind::Arguments(data::encode(&Args { paused })),
        }],
    }
}
pub(super) fn late_pause(fault: Fault, reverse: bool) -> Result<(), Error> {
    let frames = [pause_frame(0, 1, true), pause_frame(1, 1, false)];
    let mut on_time = sim();
    let mut hashes = vec![];
    for f in &frames {
        for e in f.events() {
            on_time.input(e.clone()).unwrap();
        }
        on_time.step(1);
        hashes.push(on_time.hash());
    }
    for peer in 0..2 {
        let reverse = reverse ^ (peer == 1);
        let mut late = Rollback::new(sim());
        late.fault = fault;
        late.advance([])?;
        late.advance([])?;
        for index in if reverse { [1, 0] } else { [0, 1] } {
            let report = late.receive(frames[index].clone())?;
            if !reverse && index == 0 {
                assert_eq!(late.sim().tick(), Tick(1));
                assert_eq!(report.paused_behind, Some(Tick(2)));
                assert_eq!(report.resimulated_ticks, 1);
                assert_eq!(late.receive(frames[index].clone())?.resimulated_ticks, 0);
            }
        }
        assert_eq!(late.sim().tick(), Tick(2));
        for (tick, expected) in hashes.iter().enumerate() {
            assert_eq!(late.boundary_hash(Tick(tick as u64 + 1)), *expected);
            late.confirm(Tick(tick as u64))?;
        }
    }
    Ok(())
}
#[test]
fn late_pause_and_separate_resume_terminate() {
    late_pause(Fault::None, false).unwrap();
    late_pause(Fault::None, true).unwrap();
}

pub(super) fn advance_during_stall(
    fault: Fault,
    count: usize,
    calls: u64,
    seed: usize,
) -> Result<(), Error> {
    let pause = pause_frame(0, 1, true);
    let resume = pause_frame(1, 1, false);
    let owned: Vec<_> = (2..2 + calls)
        .map(|tick| Frame::Player {
            ordinal: 0,
            tick: Tick(tick),
            player: Player(0),
            events: vec![InputEvent {
                at: Tick(tick),
                player: Player(0),
                kind: if tick == 2 {
                    InputKind::Pressed("held".into())
                } else {
                    InputKind::Released("held".into())
                },
            }],
        })
        .collect();
    let mut on_time = sim();
    let mut hashes = vec![];
    for frame in [&pause, &resume].into_iter().chain(&owned) {
        for event in frame.events() {
            on_time.input(event.clone()).unwrap();
        }
        on_time.step(1);
        hashes.push(on_time.hash());
    }
    assert_eq!(on_time.world().resource::<Seen>().value, 1);
    let stalled = seed % count;
    let mut peers: Vec<_> = (0..count).map(|_| Rollback::new(sim())).collect();
    for peer in &mut peers {
        peer.fault = fault;
        peer.advance([])?;
        peer.advance([])?;
    }
    assert_eq!(
        peers[stalled].receive(pause.clone())?.paused_behind,
        Some(Tick(2))
    );
    for frame in owned {
        for (who, peer) in peers.iter_mut().enumerate() {
            let report = peer.advance([frame.clone()])?;
            if who == stalled {
                assert_eq!(peer.sim().tick(), Tick(1));
                assert_eq!(report.paused_behind, Some(Tick(frame.tick().0 + 1)));
                assert!(peer.confirm(Tick(1)).is_err());
            } else {
                assert_eq!(peer.sim().tick(), Tick(frame.tick().0 + 1));
            }
        }
    }
    for (who, peer) in peers.iter_mut().enumerate() {
        if who == stalled {
            peer.receive(resume.clone())?;
        } else {
            for frame in if (seed + who).is_multiple_of(2) {
                [&pause, &resume]
            } else {
                [&resume, &pause]
            } {
                peer.receive(frame.clone())?;
            }
        }
        assert_eq!(peer.sim().tick(), Tick(2 + calls));
    }
    for (tick, expected) in hashes.into_iter().enumerate() {
        for peer in &mut peers {
            assert_eq!(peer.boundary_hash(Tick(tick as u64 + 1)), expected);
            peer.confirm(Tick(tick as u64))?;
        }
    }
    Ok(())
}

#[test]
fn owned_frames_advance_frontier_while_paused_behind() {
    for count in [2, 3] {
        for calls in [1, 2] {
            for stalled in 0..count {
                advance_during_stall(Fault::None, count, calls, stalled).unwrap();
            }
        }
    }
}

#[test]
fn seeded_stalled_tick_stamp_is_refused() {
    for count in [2, 3] {
        for calls in [1, 2] {
            let error = advance_during_stall(Fault::StampStalledTick, count, calls, 0)
                .expect_err("stalled tick stamp escaped");
            assert!(error.to_string().contains("frontier tick 1"), "{error}");
            eprintln!("StampStalledTick refused: peers={count} calls={calls}: {error}");
        }
    }
}

fn queue_order(fault: Fault) -> Result<(), Error> {
    let mut live = sim();
    let mut recorder = Recorder::start(&live, 1).unwrap();
    recorder.fault = fault;
    live.set_args(Args { paused: true });
    event(&mut live, InputKind::Pressed("held".into()));
    live.send("inbound", 7u64).unwrap();
    live.set_args(Args { paused: false });
    // Future stamps keep their queue order across categories too.
    for kind in [
        InputKind::Pressed("future".into()),
        InputKind::Message(Inbound {
            topic: "inbound".into(),
            payload: data::encode(&11u64),
        }),
        InputKind::Arguments(data::encode(&Args::default())),
    ] {
        live.input(InputEvent {
            at: Tick(3),
            player: Player(0),
            kind,
        })
        .unwrap();
    }
    let mut hashes = vec![];
    for _ in 0..4 {
        live.step(1);
        hashes.push(live.hash());
        recorder.observe(&live)?;
    }
    let c = recorder.finish().unwrap();
    let c = Capsule::from_text(&c.to_text()?)?;
    let c = Capsule::decode(&c.encode())?;
    let mut replay = Replay::open::<Pausing>(&c, Identity::default())?;
    for (t, hash) in hashes.iter().enumerate() {
        replay.step_to(Tick(t as u64 + 1))?;
        assert_eq!(replay.sim().hash(), *hash);
    }
    fn arrivals(frames: &mut [Frame], at: usize, hashes: &[u64]) {
        if at < frames.len() {
            for next in at..frames.len() {
                frames.swap(at, next);
                arrivals(frames, at + 1, hashes);
                frames.swap(at, next);
            }
            return;
        }
        let mut peer = Rollback::new(sim());
        for _ in hashes {
            peer.advance([]).unwrap();
        }
        for frame in frames {
            peer.receive(frame.clone()).unwrap();
        }
        for (t, hash) in hashes.iter().enumerate() {
            assert_eq!(peer.boundary_hash(Tick(t as u64 + 1)), *hash);
            peer.confirm(Tick(t as u64)).unwrap();
        }
    }
    let mut frames = c.records()[0].frames.clone();
    arrivals(&mut frames, 0, &hashes);
    Ok(())
}
#[test]
fn every_accepted_queue_order_records() {
    queue_order(Fault::None).unwrap();
}

#[test]
fn seeded_pause_spin_and_lost_frontier_are_refused() {
    assert!(late_pause(Fault::SpinOnPause, false)
        .unwrap_err()
        .to_string()
        .contains("stalled"));
    assert!(
        std::panic::catch_unwind(|| late_pause(Fault::ForgetFrontier, false).unwrap()).is_err()
    );
}
#[test]
fn seeded_queue_reordering_is_refused() {
    let error = queue_order(Fault::ReorderRecording).unwrap_err();
    assert!(error.to_string().contains("replay hash"), "{error}");
    eprintln!("queue reordering refused: {error}");
}

#[test]
#[cfg(debug_assertions)]
fn unmarked_development_messages_refuse_recording_and_capsule_reading() {
    let message = InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Message(Inbound {
            topic: format!("{}probe", development::PREFIX),
            payload: vec![],
        }),
    };
    let mut live = sim();
    let mut detached = Recorder::start(&live, 1).unwrap();
    detached.detach(Some(&live));
    live.input(message.clone()).unwrap();
    let before = live.save();
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| detached.attach(&live)));
    assert_eq!(answer.unwrap().unwrap_err().code(), "E0761");
    assert_eq!(live.save(), before);
    drop(detached);
    let mut live = sim();
    let recorder = Recorder::start(&live, 1).unwrap();
    assert!(
        matches!(live.input(message.clone()), Err(Refused::Content(e)) if e.data.code == "E0761")
    );
    let mut capsule = recorder.finish().unwrap();
    capsule.crashed = true;
    capsule.pending.push(message.clone());
    assert_eq!(
        Replay::open::<Pausing>(&capsule, Identity::default())
            .err()
            .expect("an in-memory capsule refuses reserved input")
            .code(),
        "E0761"
    );
    assert_eq!(
        Capsule::decode(&capsule.encode()).unwrap_err().code(),
        "E0761"
    );
    capsule.pending.clear();
    live.input(message).unwrap();
    assert_eq!(Recorder::start(&live, 1).err().unwrap().code(), "E0761");
    capsule.starting_save = Some(live.save());
    assert_eq!(
        Capsule::decode(&capsule.encode()).unwrap_err().code(),
        "E0761"
    );
}

#[test]
#[cfg(debug_assertions)]
fn unmarked_development_frame_is_refused_without_a_decode() {
    let mut live = sim();
    let mut recorder = Recorder::start(&live, 1).unwrap();
    live.send("inbound", 7u64).unwrap();
    live.step(1);
    recorder.observe(&live).unwrap();
    let mut capsule = recorder.finish().unwrap();
    let Frame::Messages { events, .. } = &mut capsule.records[0].frames[0] else {
        unreachable!()
    };
    let InputKind::Message(message) = &mut events[0].kind else {
        unreachable!()
    };
    message.topic = format!("{}probe", development::PREFIX);
    capsule.rechain();
    assert_eq!(
        Supply::new(capsule.clone(), &sim()).err().unwrap().code(),
        "E0761"
    );
    assert_eq!(
        Replay::open::<Pausing>(&capsule, Identity::default())
            .err()
            .unwrap()
            .code(),
        "E0761"
    );
}

#[cfg(exact_game_two_contacts)]
#[test]
fn one_thumb_keeps_steering_while_the_other_jumps_in_live_and_replayed_ticks() {
    use ContactSlot::{First, Second};
    use PointerPhase::{Cancel, Down, Move, Up};

    #[derive(Default, Clone, Copy, Data)]
    struct Controls {
        steering: bool,
        jump_held: bool,
        jumps: u32,
        position: i32,
    }
    components! { resources: [Controls] }
    struct Gamepad;
    impl Game for Gamepad {
        type Args = ();
        fn registration() -> Registration {
            Registration::new().list(list())
        }
        fn setup(w: &mut World, _: &()) {
            w.insert_resource(Controls::default());
        }
        fn tick(w: &mut World, input: &Input, _: &()) {
            let mut controls = w.resource_mut::<Controls>();
            for (slot, p) in input.player(Player(0)).contacts() {
                let held = matches!(p.phase, Down | Move);
                match slot {
                    First => {
                        controls.steering = held;
                        controls.position = p.position[0];
                    }
                    Second => {
                        controls.jump_held = held;
                        controls.jumps += u32::from(p.phase == Down);
                    }
                }
            }
        }
    }

    let mut live = Sim::new::<Gamepad>((), 0, Identity::default()).unwrap();
    let mut record = Recorder::start(&live, 1).unwrap();
    let steps: &[&[(ContactSlot, PointerPhase, i32)]] = &[
        &[(First, Down, 10), (First, Move, 20), (Second, Down, 90)],
        &[(Second, Up, 90), (First, Move, 30)],
        &[(Second, Down, 85), (First, Up, 30)],
        &[(Second, Cancel, 85)],
        &[(First, Down, 15), (Second, Down, 95)],
        &[(First, Cancel, 15), (Second, Cancel, 95)],
    ];
    let expected = [
        (true, true, 1, 20),
        (true, false, 1, 30),
        (false, true, 2, 30),
        (false, false, 2, 30),
        (true, true, 3, 15),
        (false, false, 3, 15),
    ];
    let mut hashes = Vec::new();
    for (samples, state) in steps.iter().zip(expected) {
        for &(slot, phase, x) in *samples {
            let p = Pointer {
                position: [x, 0],
                view_size: [100, 100],
                view: 0,
                phase,
                ray: None,
            };
            event(&mut live, InputKind::Contact(slot, p));
        }
        live.step(1);
        let c = live.world().resource::<Controls>();
        assert_eq!((c.steering, c.jump_held, c.jumps, c.position), state);
        record.observe(&live).unwrap();
        hashes.push(live.hash());
    }
    let source = record.finish().unwrap();
    let capsule = Capsule::from_text(&source.to_text().unwrap()).unwrap();
    let capsule = Capsule::decode(&capsule.encode()).unwrap();
    let mut replay = Replay::open::<Gamepad>(&capsule, Identity::default()).unwrap();
    for (index, hash) in hashes.iter().enumerate() {
        replay.step_to(Tick(index as u64 + 1)).unwrap();
        assert_eq!(replay.sim().hash(), *hash);
    }
}
