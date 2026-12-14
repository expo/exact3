//! Cross-thread live timestamp placement and late-input clamping on both the
//! plain `input` path and the `devices` path (LLP 1221.000 D3.2).
use exact_game_core::{
    components, data, Data, Game, Identity, Input, InputEvent, InputKind, Player, Registration,
    Tick, World,
};
use exact_game_session::Bindings;
use exact_game_web::{devices, Renderer, Session, WebGame};

#[derive(Clone, Debug, PartialEq, Eq, Data)]
struct Entry {
    tick: u64,
    #[data(owned)]
    name: String,
}
#[derive(Clone, Default, Data)]
struct Log(#[data(owned)] Vec<Entry>);
components! { resources: [Log] }

struct Recorder;

impl Game for Recorder {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(world: &mut World, _: &u32) {
        world.insert_resource(Log::default());
    }
    fn tick(world: &mut World, input: &Input, _: &u32) {
        let tick = world.tick().0;
        let player = input.player(Player(0));
        let pressed: Vec<String> = ["late", "early", "second", "post", "wait"]
            .into_iter()
            .filter(|name| player.pressed(name))
            .map(str::to_string)
            .collect();
        let mut log = world.resource_mut::<Log>();
        for name in pressed {
            log.0.push(Entry { tick, name });
        }
    }
}

impl WebGame for Recorder {
    fn producers(_: &mut Renderer) {}
    fn identity() -> Identity {
        Identity {
            logic: 0x7469_6d65_0001,
            content: 0,
        }
    }
}

fn make_session() -> Session {
    let mut s = Session::new(1, 0);
    s.bytes = data::encode(&0u32);
    s.bytes.extend(1u64.to_le_bytes());
    assert_eq!(s.make::<Recorder>(), 0, "{}", s.message);
    s
}

fn live_turn(s: &mut Session, now_ms: f64) -> (bool, u32) {
    assert_eq!(s.live(now_ms), 0, "{}", s.message);
    let rest = (s.output[0] & 2) != 0;
    let ticks = u32::from_le_bytes(s.output[5..9].try_into().unwrap());
    (rest, ticks)
}

fn log_of(s: &Session) -> Vec<(u64, String)> {
    s.world()
        .expect("made")
        .world()
        .resource::<Log>()
        .0
        .iter()
        .map(|e| (e.tick, e.name.clone()))
        .collect()
}

fn press_plain(s: &mut Session, action: &str, stamp_ms: Option<f64>) {
    if let Some(at) = stamp_ms {
        s.stamp(at);
    }
    let event = InputEvent {
        at: Tick(s.next_tick()),
        player: Player(0),
        kind: InputKind::Pressed(action.into()),
    };
    s.bytes = data::encode(&event);
    assert_eq!(s.input(), 0, "{}", s.message);
}

fn run_plain_scenario(use_stamps: bool) -> Result<(), String> {
    let mut s = make_session();
    assert_eq!(live_turn(&mut s, 0.0).1, 0);
    assert_eq!(s.next_tick(), 0);

    // Queue three live inputs before a 2-tick frame at t = 34 ms (open ticks 0 and 1):
    // - "late" at -10 ms (pre-worker negative rebased timestamp, age 44 ms >= 2 ticks -> tick 0, clamped)
    // - "early" at 12 ms (age 22 ms -> 1 tick ago -> tick 0, open)
    // - "second" at 28 ms (age 6 ms -> 0 ticks ago -> tick 1, open)
    press_plain(&mut s, "second", use_stamps.then_some(28.0));
    press_plain(&mut s, "late", use_stamps.then_some(-10.0));
    press_plain(&mut s, "early", use_stamps.then_some(12.0));

    let (_, ran) = live_turn(&mut s, 34.0);
    if ran != 2 || s.next_tick() != 2 {
        return Err(format!("expected 2 ticks, ran {ran}"));
    }
    let committed = log_of(&s);
    let expected_first = vec![
        (0, "late".to_string()),
        (0, "early".to_string()),
        (1, "second".to_string()),
    ];
    if committed != expected_first {
        return Err(format!("expected {expected_first:?}, got {committed:?}"));
    }
    if s.clamped() != 1 {
        return Err(format!("expected 1 clamped input, got {}", s.clamped()));
    }

    // Tick-commit boundary: ticks 0 and 1 already committed (idle session rested).
    // A late input captured at t = 25 ms arrives now: first rAF at 50 ms wakes the
    // clock (k = 0, must stay awake), second rAF at 67 ms runs tick 2 and clamps
    // the late input to tick 2 without mutating committed ticks 0..=1.
    press_plain(&mut s, "post", use_stamps.then_some(25.0));
    let (rest0, ran0) = live_turn(&mut s, 50.0);
    if ran0 != 0 || rest0 {
        return Err(format!(
            "wake frame should wait awake: ran={ran0}, rest={rest0}"
        ));
    }
    let (_, ran) = live_turn(&mut s, 67.0);
    assert_eq!(ran, 1);
    let after_boundary = log_of(&s);
    if &after_boundary[..3] != committed.as_slice() {
        return Err("committed ticks mutated".into());
    }
    if after_boundary.get(3) != Some(&(2, "post".to_string())) || s.clamped() != 2 {
        return Err(format!(
            "late input not clamped to tick 2: log={after_boundary:?}, clamped={}",
            s.clamped()
        ));
    }

    // Sub-tick display frame (k = 0 at 120 Hz): input captured at t = 75 ms waits
    // across k = 0 at t = 78 ms (keeping the session awake) and lands open on tick 3 at t = 95 ms.
    press_plain(&mut s, "wait", use_stamps.then_some(80.0));
    let (rest_wake, ran_wake) = live_turn(&mut s, 76.0);
    if ran_wake != 0 || rest_wake {
        return Err(format!(
            "k=0 wake should stay awake: ran={ran_wake}, rest={rest_wake}"
        ));
    }
    let (rest_sub, ran_sub) = live_turn(&mut s, 82.0);
    if ran_sub != 0 || rest_sub {
        return Err(format!(
            "k=0 sub-tick should wait awake: ran={ran_sub}, rest={rest_sub}"
        ));
    }
    let (_, ran1) = live_turn(&mut s, 93.0);
    assert_eq!(ran1, 1);
    if log_of(&s).last() != Some(&(3, "wait".to_string())) || s.clamped() != 2 {
        return Err(format!(
            "waiting input misplaced: {:?}, clamped={}",
            log_of(&s),
            s.clamped()
        ));
    }
    Ok(())
}

#[test]
fn plain_input_places_across_multi_tick_frame_and_clamps_late_inputs() {
    run_plain_scenario(true).unwrap();
}

#[test]
fn seeded_unstamped_live_input_misplaces_second_tick_and_is_refused() {
    let err = run_plain_scenario(false).expect_err("unstamped live inputs must fail placement law");
    assert!(
        err.contains("expected [(0, \"late\"), (0, \"early\"), (1, \"second\")]"),
        "{err}"
    );
}

#[test]
fn device_events_place_across_multi_tick_frame_and_clamp_late_inputs() {
    let mut s = make_session();
    let mut bindings = Bindings::new();
    bindings.bind_action(Player(0), "late", "KeyL").unwrap();
    bindings.bind_action(Player(0), "early", "KeyE").unwrap();
    bindings.bind_action(Player(0), "second", "KeyS").unwrap();
    bindings.bind_action(Player(0), "post", "KeyP").unwrap();
    assert_eq!(devices::install(&mut s, bindings), 0, "{}", s.message);

    assert_eq!(live_turn(&mut s, 0.0).1, 0);

    for (code, at) in [("KeyS", 28.0), ("KeyL", -10.0), ("KeyE", 12.0)] {
        s.stamp(at);
        s.bytes = code.as_bytes().to_vec();
        assert_eq!(devices::key(&mut s, true), 0, "{}", s.message);
    }
    let (_, ran) = live_turn(&mut s, 34.0);
    assert_eq!(ran, 2);
    let committed = log_of(&s);
    assert_eq!(
        committed,
        vec![
            (0, "late".to_string()),
            (0, "early".to_string()),
            (1, "second".to_string()),
        ]
    );
    assert_eq!(s.clamped(), 1);

    // Late device press arriving after ticks 0 and 1 committed clamps to tick 2.
    s.stamp(25.0);
    s.bytes = b"KeyP".to_vec();
    assert_eq!(devices::key(&mut s, true), 0, "{}", s.message);
    let (rest0, ran0) = live_turn(&mut s, 50.0);
    assert_eq!((rest0, ran0), (false, 0));
    let (_, ran) = live_turn(&mut s, 67.0);
    assert_eq!(ran, 1);
    let after = log_of(&s);
    assert_eq!(&after[..3], committed.as_slice());
    assert_eq!(after[3], (2, "post".to_string()));
    assert_eq!(s.clamped(), 2);
}

#[test]
fn deferred_payloads_keep_clock_order_until_a_successful_load() {
    use std::{cell::RefCell, rc::Rc};
    type Sample = (Rc<RefCell<Vec<u8>>>, u8);
    let mut session = make_session();
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let enqueue = |s: &mut Session, at, value: u8| {
        let sample: Sample = (Rc::clone(&delivered), value);
        s.enqueue_deferred(at, sample, |_, payload| {
            let (log, value) = *payload.downcast::<Sample>().unwrap();
            log.borrow_mut().push(value);
            Ok(())
        });
    };
    assert_eq!(session.save(), 0);
    let save = session.output.clone();
    enqueue(&mut session, 2.0, 2);
    enqueue(&mut session, 1.0, 1);
    enqueue(&mut session, 2.0, 3);
    session.bytes.clear();
    assert_ne!(session.load(), 0);
    assert!(delivered.borrow().is_empty());
    session.flush_queued().unwrap();
    assert_eq!(*delivered.borrow(), [1, 2, 3]);

    enqueue(&mut session, 3.0, 4);
    session.bytes = save;
    assert_eq!(session.load(), 0);
    session.flush_queued().unwrap();
    assert_eq!(*delivered.borrow(), [1, 2, 3]);
    assert_eq!(Rc::strong_count(&delivered), 1);
}

#[test]
fn recoverable_refusal_requeues_remaining_queued_device_events_in_live_and_flush() {
    let mut s = make_session();
    let mut bindings = Bindings::new();
    bindings.bind_action(Player(0), "late", "KeyL").unwrap();
    bindings.bind_action(Player(0), "second", "KeyS").unwrap();
    bindings
        .bind_axis(
            Player(0),
            "look",
            exact_game_session::POINTER_MOTION,
            exact_game_session::AxisConfig::default(),
        )
        .unwrap();
    assert_eq!(devices::install(&mut s, bindings), 0, "{}", s.message);

    // 1. live_placed path: enqueue KeyL down, then non-finite pointer motion (refused),
    //    then KeyL up + KeyS down. Refusal must NOT drop KeyL up or KeyS down.
    assert_eq!(live_turn(&mut s, 0.0).1, 0);
    s.stamp(5.0);
    s.bytes = b"KeyL".to_vec();
    assert_eq!(devices::key(&mut s, true), 0);
    assert_eq!(live_turn(&mut s, 17.0).1, 1);

    // Lock pointer so motion is evaluated and non-finite delta triggers recoverable refusal.
    assert_eq!(devices::lock(&mut s, true), 0);
    s.stamp(20.0);
    assert_eq!(devices::motion(&mut s, [f64::NAN, 0.0]), 0);
    s.stamp(21.0);
    s.bytes = b"KeyL".to_vec();
    assert_eq!(devices::key(&mut s, false), 0);
    s.stamp(22.0);
    s.bytes = b"KeyS".to_vec();
    assert_eq!(devices::key(&mut s, true), 0);

    // First live call after rest wakes the clock (k = 0); second runs ticks and hits the refusal.
    let (rest_wake, ran_wake) = live_turn(&mut s, 34.0);
    assert_eq!((rest_wake, ran_wake), (false, 0));
    assert_eq!(s.live(51.0), 1, "non-finite motion must be refused");
    assert!(!s.panicked(), "recoverable refusal must not poison session");

    // Next live call drains the preserved KeyL release + KeyS press cleanly!
    let (_, ran) = live_turn(&mut s, 68.0);
    assert!(ran >= 1);
    let log = log_of(&s);
    assert!(
        log.iter().any(|(_, name)| name == "second"),
        "queued KeyS press after refusal was dropped: {log:?}"
    );
    // Verify KeyL release was delivered (not stuck held): pressing KeyL again emits another "late".
    let before_late = log.iter().filter(|(_, n)| n == "late").count();
    s.stamp(72.0);
    s.bytes = b"KeyL".to_vec();
    assert_eq!(devices::key(&mut s, true), 0);
    let _ = live_turn(&mut s, 85.0);
    let _ = live_turn(&mut s, 102.0);
    let after_late = log_of(&s).iter().filter(|(_, n)| n == "late").count();
    assert_eq!(
        after_late,
        before_late + 1,
        "KeyL release after refusal was dropped, leaving key stuck held"
    );

    // A refused flush leaves focus loss and the subsequent page press queued in order.
    s.stamp(105.0);
    assert_eq!(devices::motion(&mut s, [f64::INFINITY, 0.0]), 0);
    s.stamp(106.0);
    assert_eq!(devices::focus(&mut s, false), 0);
    s.stamp(107.0);
    s.bytes = b"post".to_vec();
    assert_eq!(devices::action(&mut s, true), 0);
    assert_eq!(
        s.advance(1),
        1,
        "flush_queued must refuse non-finite motion"
    );
    let post = exact_game_session::Held::Action("post".into());
    assert!(!s.shared().held().contains(&post));
    assert_eq!(s.advance(1), 0, "remaining Focus(false) must flush cleanly");
    assert!(s.shared().held().contains(&post));
    assert_eq!(log_of(&s).last().unwrap().1, "post");
    // Because Focus(false) released held KeyL, pressing KeyL again emits a new "late" edge.
    s.bytes = b"KeyL".to_vec();
    assert_eq!(devices::key(&mut s, true), 0);
    assert_eq!(s.advance(1), 0);
    let final_late = log_of(&s).iter().filter(|(_, n)| n == "late").count();
    assert_eq!(
        final_late,
        after_late + 1,
        "Focus(false) after flush_queued refusal was dropped, leaving KeyL stuck held"
    );
}
