use exact_game_core::*;
use exact_game_session::{At, Bindings, DeviceEvent, Held, Origin, Seed, Session};

#[derive(Clone, Copy, Default, Data)]
struct Args {
    paused: bool,
}
struct Idle;
impl Game for Idle {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().pause("paused")
    }
    fn setup(_: &mut World, _: &Args) {}
    fn tick(_: &mut World, _: &Input, _: &Args) {}
}
fn session() -> Session {
    let mut s = Session::new(1, 0);
    s.make(|| {
        Ok(Origin::of::<Idle>(
            Identity::default(),
            data::encode(&Args::default()),
            0,
            |_| {},
        ))
    })
    .unwrap();
    s
}
fn pointer(view: u32, phase: PointerPhase, x: f64) -> DeviceEvent {
    DeviceEvent::Pointer(At {
        view: ViewId(view),
        at: [x, 10.0],
        origin: [0.0; 2],
        ratio: 1.0,
        phase,
    })
}
fn contact_script(phase: PointerPhase, rewind: bool, seed: Option<Seed>) {
    let mut s = session();
    s.seed = seed;
    s.attach(ViewId(0), [100.0; 2], 1.0).unwrap();
    s.attach(ViewId(1), [100.0; 2], 1.0).unwrap();
    s.devices(Bindings::new()).unwrap();
    s.device(pointer(0, PointerPhase::Down, 10.0)).unwrap();
    s.advance(1).unwrap();
    let held = s.held().to_vec();
    s.hold().unwrap();
    s.device(pointer(1, phase, 20.0)).unwrap();
    assert_eq!(s.held(), held, "another view changed the held contact");
    let save = s.save().unwrap();
    let hash = s.hash().unwrap();
    if rewind {
        s.rewind().unwrap();
    } else {
        s.load(&save).unwrap();
        s.resume(held).unwrap();
    }
    if !rewind {
        assert_eq!(
            s.hash().unwrap(),
            hash,
            "explicit resume queued a cancellation"
        );
    }
    let tracing = s.read(|sim| sim.record_inputs()).unwrap();
    s.device(pointer(0, PointerPhase::Move, 30.0)).unwrap();
    s.advance(1).unwrap();
    let events = s.read(|sim| sim.inputs_queued(0).unwrap()).unwrap();
    assert_eq!(events.len(), usize::from(!rewind));
    assert!(
        rewind
            || matches!(&events[0].1.kind, InputKind::Pointer(p) if p.view == 0 && p.phase == PointerPhase::Move)
    );
    drop(tracing);
    s.device(DeviceEvent::Focus(false)).unwrap();
    assert!(!s.held().iter().any(|h| matches!(h, Held::Contact(_))));
}
#[test]
fn another_views_events_leave_the_contact_until_withdrawal() {
    for phase in [
        PointerPhase::Move,
        PointerPhase::Up,
        PointerPhase::Cancel,
        PointerPhase::Down,
    ] {
        for rewind in [false, true] {
            contact_script(phase, rewind, None);
        }
    }
}

fn waiting(target: u64, loaded: bool, paused: bool, seed: Option<Seed>) {
    let mut s = session();
    s.seed = seed;
    s.input(InputEvent {
        at: Tick(target),
        player: Player(0),
        kind: InputKind::Pressed("go".into()),
    })
    .unwrap();
    if loaded {
        let save = s.save().unwrap();
        s.load(&save).unwrap();
    }
    if paused {
        s.input(InputEvent {
            at: Tick(0),
            player: Player(0),
            kind: InputKind::Arguments(data::encode(&Args { paused: true })),
        })
        .unwrap();
    }
    s.live(0).unwrap();
    let turn = s.live(20_000_000).unwrap();
    assert!(!turn.draw, "future input requested an unchanged frame");
    assert_eq!(s.read(Sim::tick).unwrap(), Tick(u64::from(!paused)));
    assert_eq!(s.wants(), !paused, "queued input did not keep wants awake");
    assert_eq!(s.rest(false), paused, "queued input allowed rest");
    if !paused {
        s.advance(target).unwrap();
        assert!(!s.wants());
        assert!(s.rest(false));
    }
}
#[test]
fn future_input_keeps_the_session_awake_until_admitted() {
    for target in [10, 80] {
        for loaded in [false, true] {
            for paused in [false, true] {
                waiting(target, loaded, paused, None);
            }
        }
    }
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "another view changed the held contact")]
fn seeded_foreign_contact_is_refused() {
    contact_script(PointerPhase::Move, false, Some(Seed::ForeignContact));
}
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "queued input did not keep wants awake")]
fn seeded_future_input_rest_is_refused() {
    waiting(10, false, false, Some(Seed::FutureInputRests));
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "future input requested an unchanged frame")]
fn seeded_future_input_frame_is_refused() {
    waiting(10, false, false, Some(Seed::FutureInputDraws));
}

fn arriving_input(seed: Option<Seed>) {
    use exact_game_asset::catalogue::{self, Cells, Entry, Place};
    use exact_game_asset::record::{self, Cut, Sampling};
    use exact_game_asset::{Kind, START};
    let mut s = session();
    s.seed = seed;
    s.input(InputEvent {
        at: Tick(80),
        player: Player(0),
        kind: InputKind::Pressed("go".into()),
    })
    .unwrap();
    s.live(0).unwrap();
    s.live(20_000_000).unwrap();
    assert!(!s.nudged());
    let bytes = record::write_picture(
        [1; 2],
        Sampling::Nearest,
        0,
        Cut::Grid { cols: 1, rows: 1 },
        &[0, 0, 0, 255],
    );
    let mut hash = data::Hasher::new();
    hash.bytes(&bytes);
    let digest = hash.finish();
    let entry = Entry {
        handle: 1,
        digest,
        group: START,
        bytes: bytes.len() as u32,
        kind: Kind::Picture,
        place: Place::Nearest,
        sampling: Sampling::Nearest,
        border: 0,
        layer: 0,
        origin: [0; 2],
        size: [1; 2],
        cells: Cells::Grid([1; 2]),
        keepers: 0,
    };
    s.shelve(
        catalogue::write(1, [1, 0], &[entry], &[]),
        |_, _| {},
        |_, arrival| arrival.step(&mut |_, _, _| {}),
    )
    .unwrap();
    assert_eq!(s.wanted().unwrap(), vec![digest]);
    let before = s.save().unwrap();
    for n in 1..=8 {
        let turn = s.live(n * 1_000_000_000).unwrap();
        assert_eq!(turn.ticks, 0);
        assert!(!turn.draw);
        assert!(!s.wants(), "queued input polls while assets arrive");
        assert!(s.rest(false));
        assert!(s.clock().resting());
        assert_eq!(s.save().unwrap(), before);
    }
    s.record(digest, bytes).unwrap();
    s.live(9_000_000_000).unwrap();
    assert!(s.arrived());
    assert!(s.wants());
    assert!(!s.rest(false));
    s.advance(80).unwrap();
    assert!(!s.wants());
    assert!(s.rest(false));
}
#[test]
fn queued_input_rests_while_required_assets_arrive() {
    arriving_input(None);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "queued input polls while assets arrive")]
fn seeded_arriving_input_poll_is_refused() {
    arriving_input(Some(Seed::ArrivingInputPolls));
}

#[cfg(exact_game_two_contacts)]
#[test]
fn ending_one_slot_flushes_its_moves_and_focus_releases_the_other() {
    use ContactSlot::{First, Second};
    use PointerPhase::{Cancel, Down, Move, Up};
    let mut s = session();
    s.attach(ViewId(0), [100.; 2], 1.).unwrap();
    s.devices(Bindings::new()).unwrap();
    let _recording = s.read(|sim| sim.record_inputs()).unwrap();
    let sample = |slot, phase, x| {
        let DeviceEvent::Pointer(at) = pointer(0, phase, x) else {
            unreachable!()
        };
        DeviceEvent::Contact(slot, at)
    };
    for (slot, phase, x) in [
        (First, Down, 10.),
        (Second, Down, 20.),
        (First, Move, 80.),
        (Second, Move, 90.),
        (First, Move, 30.),
        (Second, Move, 40.),
        (Second, Up, 40.),
    ] {
        s.device(sample(slot, phase, x)).unwrap();
    }
    s.device(DeviceEvent::Focus(false)).unwrap();
    s.advance(1).unwrap();
    let events: Vec<_> = s
        .read(|sim| sim.inputs_queued(0).unwrap())
        .unwrap()
        .into_iter()
        .filter_map(|(_, e)| {
            let InputKind::Contact(slot, p) = e.kind else {
                return None;
            };
            Some((slot, p.phase, p.position[0] / 64))
        })
        .collect();
    assert_eq!(
        events,
        [
            (First, Down, 10),
            (Second, Down, 20),
            (Second, Move, 90),
            (Second, Move, 40),
            (Second, Up, 40),
            (First, Move, 80),
            (First, Move, 30),
            (First, Cancel, 30)
        ]
    );
    assert!(s.read(Sim::contact_cancellations).unwrap().is_empty());
}
