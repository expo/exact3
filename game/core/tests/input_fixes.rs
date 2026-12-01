use exact_game_core::*;

fn fixture_bytes(text: &str) -> Vec<u8> {
    fn nibble(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            _ => panic!("save fixture contains a non-hexadecimal byte"),
        }
    }
    let digits: Vec<_> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    assert_eq!(digits.len() % 2, 0, "save fixture contains a half byte");
    digits
        .chunks_exact(2)
        .map(|pair| nibble(pair[0]) << 4 | nibble(pair[1]))
        .collect()
}

#[derive(Clone, Copy, Default, Data)]
pub struct Args {
    paused: bool,
}
#[derive(Clone, Copy, Default, Data)]
struct Observed {
    held: bool,
    pressed: bool,
    released: bool,
    buffered: bool,
    axis: [f32; 2],
}
components! { resources: [Observed] }
struct GameWithPause;
impl Game for GameWithPause {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("paused")
    }
    fn setup(w: &mut World, _: &Args) {
        w.insert_resource(Observed::default());
    }
    fn tick(w: &mut World, i: &Input, _: &Args) {
        let p = i.player(Player(0));
        *w.resource_mut::<Observed>() = Observed {
            held: p.held("jump"),
            pressed: p.pressed("jump"),
            released: p.released("jump"),
            buffered: p.pressed_within("jump", 60),
            axis: p.axis("move"),
        };
    }
}
#[cfg(debug_assertions)]
type Seed = Option<InputFault>;
#[cfg(not(debug_assertions))]
type Seed = Option<()>;
fn seeded(seed: Seed) -> Sim {
    let mut s = sim();
    #[cfg(debug_assertions)]
    if let Some(f) = seed {
        s.inject_input_fault(f);
    }
    #[cfg(not(debug_assertions))]
    let _ = (&mut s, seed);
    s
}
fn sim() -> Sim {
    Sim::new::<GameWithPause>(Args::default(), 0, Identity::default()).unwrap()
}
fn input(s: &mut Sim, k: InputKind) {
    s.input(InputEvent {
        at: s.tick(),
        player: Player(0),
        kind: k,
    })
    .unwrap();
}
fn pause(s: &mut Sim, paused: bool) {
    s.set_args(Args { paused });
}

fn check_pending_press_and_axis_fold_with_their_release(seed: Seed) {
    let mut s = seeded(seed);
    input(&mut s, InputKind::Pressed("jump".into()));
    input(&mut s, InputKind::Axis("move".into(), [1.0, 0.0]));
    pause(&mut s, true);
    input(&mut s, InputKind::Released("jump".into()));
    input(&mut s, InputKind::Axis("move".into(), [0.25, 0.0]));
    pause(&mut s, false);
    s.step(1);
    let w = s.world();
    let o = w.resource::<Observed>();
    assert!(
        !o.held && !o.pressed && !o.buffered,
        "queued press stuck or buffered"
    );
    assert_eq!(o.axis, [0.25, 0.0]);
}

#[test]
fn pending_press_and_axis_fold_with_their_release() {
    check_pending_press_and_axis_fold_with_their_release(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_pending_press_and_axis_fold_with_their_release_is_refused() {
    assert!(
        std::panic::catch_unwind(
            || check_pending_press_and_axis_fold_with_their_release(Some(
                InputFault::FoldDropsReleases
            ))
        )
        .is_err()
    );
}

fn check_paused_press_is_held_without_edges_or_buffer(seed: Seed) {
    let mut s = seeded(seed);
    pause(&mut s, true);
    input(&mut s, InputKind::Pressed("jump".into()));
    pause(&mut s, false);
    s.step(1);
    let w = s.world();
    let o = w.resource::<Observed>();
    assert!(
        o.held && !o.pressed && !o.buffered,
        "pause fold lost held state or invented a press"
    );
}

#[test]
fn paused_press_is_held_without_edges_or_buffer() {
    check_paused_press_is_held_without_edges_or_buffer(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_paused_press_is_held_without_edges_or_buffer_is_refused() {
    assert!(
        std::panic::catch_unwind(|| check_paused_press_is_held_without_edges_or_buffer(Some(
            InputFault::FoldReportsPress
        )))
        .is_err()
    );
}

#[test]
fn whole_pause_hold_has_no_edge_and_tap_has_no_buffer() {
    let mut s = sim();
    input(&mut s, InputKind::Pressed("jump".into()));
    s.step(1);
    pause(&mut s, true);
    pause(&mut s, false);
    s.step(1);
    let w = s.world();
    let o = w.resource::<Observed>();
    assert!(o.held && !o.pressed && !o.released);
    let mut s = sim();
    pause(&mut s, true);
    input(&mut s, InputKind::Pressed("jump".into()));
    input(&mut s, InputKind::Released("jump".into()));
    pause(&mut s, false);
    s.step(1);
    let w = s.world();
    let o = w.resource::<Observed>();
    assert!(!o.held && !o.pressed && !o.released && !o.buffered);
}

fn check_buffered_press_order_is_canonical(seed: Seed) {
    let mut a = seeded(seed);
    let mut b = seeded(seed);
    for n in ["a", "b"] {
        input(&mut a, InputKind::Pressed(n.into()));
    }
    for n in ["b", "a"] {
        input(&mut b, InputKind::Pressed(n.into()));
    }
    a.step(1);
    b.step(1);
    assert_eq!(a.hash(), b.hash(), "press order changed hash");
    assert_eq!(a.save(), b.save(), "press order changed save");
}

#[test]
fn buffered_press_order_is_canonical() {
    check_buffered_press_order_is_canonical(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_buffered_press_order_is_canonical_is_refused() {
    assert!(
        std::panic::catch_unwind(|| check_buffered_press_order_is_canonical(Some(
            InputFault::ArrivalOrderedPresses
        )))
        .is_err()
    );
}

fn check_mid_advance_pause_presents_stopping_tick_once(seed: Seed) {
    let mut s = seeded(seed);
    s.input(InputEvent {
        at: Tick(5),
        player: Player(0),
        kind: InputKind::Arguments(exact_game_data::encode(&Args { paused: true })),
    })
    .unwrap();
    let mut ticks = vec![];
    s.advance_with(10, &Settings::default(), &mut |s| ticks.push(s.tick()));
    assert_eq!(s.tick(), Tick(5), "paused tick ran");
    assert_eq!(ticks, [Tick(5)], "stopping tick presented twice");
}

struct BadPause;
impl Game for BadPause {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("missing")
    }
    fn setup(_: &mut World, _: &Args) {}
    fn tick(_: &mut World, _: &Input, _: &Args) {}
}
#[test]
fn mid_advance_pause_presents_stopping_tick_once() {
    check_mid_advance_pause_presents_stopping_tick_once(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_mid_advance_pause_presents_stopping_tick_once_is_refused() {
    assert!(
        std::panic::catch_unwind(|| check_mid_advance_pause_presents_stopping_tick_once(Some(
            InputFault::DuplicatePresent
        )))
        .is_err()
    );
}

#[test]
fn load_refuses_invalid_pause_declaration() {
    assert!(
        matches!(
            Sim::load::<BadPause>(&sim().save()),
            Err(LoadError::Registration(SimError::Pause { .. }))
        ),
        "load ignored invalid pause declaration"
    );
}

#[test]
fn malformed_arguments_are_refused_before_queueing() {
    let mut s = sim();
    let before = s.hash();
    assert!(
        s.input(InputEvent {
            at: Tick(0),
            player: Player(0),
            kind: InputKind::Arguments(vec![])
        })
        .is_err(),
        "malformed args queued"
    );
    assert_eq!(s.hash(), before);
}

#[test]
fn previous_save_without_buffer_loads_and_continues() {
    let bytes = fixture_bytes(include_str!("fixtures/input-v3.hex.txt"));
    let mut loaded = Sim::load::<GameWithPause>(&bytes).expect("previous save refused");
    assert_eq!(
        u32::from_le_bytes(loaded.save()[8..12].try_into().unwrap()),
        5
    );
    loaded.step(1);
    assert!(!loaded.world().resource::<Observed>().buffered);
    let mut twin = sim();
    twin.step(1);
    assert_eq!(loaded.hash(), twin.hash());
}

fn check_distinct_buffered_actions_are_bounded_by_name(seed: Seed) {
    let mut s = seeded(seed);
    for n in 0..256 {
        input(&mut s, InputKind::Pressed(format!("action{n}")));
    }
    let before = s.hash();
    let result = s.input(InputEvent {
        at: s.tick(),
        player: Player(0),
        kind: InputKind::Pressed("overflow".into()),
    });
    assert!(result.is_err(), "buffer accepted action past 256");
    let why = result.unwrap_err().to_string();
    assert!(why.contains("overflow") && why.contains("256"));
    assert_eq!(s.hash(), before);
}

#[test]
fn distinct_buffered_actions_are_bounded_by_name() {
    check_distinct_buffered_actions_are_bounded_by_name(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_distinct_buffered_actions_are_bounded_by_name_is_refused() {
    assert!(
        std::panic::catch_unwind(|| check_distinct_buffered_actions_are_bounded_by_name(Some(
            InputFault::UnboundedPresses
        )))
        .is_err()
    );
}

#[cfg(debug_assertions)]
fn check_work(seed: Seed) {
    // E due events, H held actions, B buffered presses, F retained future events.
    // Charge comparisons, map operations, scanned rows and vector moves.
    // Bound: 32 + 16*(E+H+B)*(1+ceil(log2(E+H+B+1))) + F.
    for n in [16, 128usize] {
        let mut s = seeded(seed);
        for i in 0..n {
            input(&mut s, InputKind::Pressed(format!("a{i:03}")));
        }
        s.step(1);
        pause(&mut s, true);
        let before = s.input_work().0;
        for _ in 0..n {
            assert!(s.is_paused());
        }
        assert_eq!(s.input_work().0 - before, 0, "pause read did work");
        let future = 64 * n;
        for _ in 0..future {
            s.input(InputEvent {
                at: Tick(100),
                player: Player(0),
                kind: InputKind::Message(Inbound {
                    topic: "future".into(),
                    payload: vec![],
                }),
            })
            .unwrap();
        }
        for i in (0..n - 2).rev() {
            input(&mut s, InputKind::Released(format!("a{i:03}")));
        }
        pause(&mut s, false);
        let before = s.input_work().1;
        let started = std::time::Instant::now();
        s.step(1);
        let visits = s.input_work().1 - before;
        let rows = 3 * n;
        let bound = 32 + 16 * rows * (1 + (rows + 1).next_power_of_two().ilog2() as usize) + future;
        eprintln!(
            "fold E={n} H={n} B={n} F={future}: work={visits}, bound={bound}, us={}",
            started.elapsed().as_micros()
        );
        assert!(
            visits >= future + 3 * n,
            "fold work omits retained rows or moves"
        );
        assert!(
            visits <= bound,
            "fold revisited interval or retained events"
        );
    }
}
#[cfg(debug_assertions)]
#[test]
fn pause_reads_are_free_and_fold_counts_all_work() {
    check_work(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_pause_reencoding_is_refused() {
    assert!(std::panic::catch_unwind(|| check_work(Some(InputFault::PauseReencodes))).is_err());
}
#[cfg(debug_assertions)]
#[test]
fn seeded_quadratic_fold_is_refused() {
    assert!(std::panic::catch_unwind(|| check_work(Some(InputFault::FoldScansQueue))).is_err());
}

#[cfg(debug_assertions)]
fn check_argument_work(seed: Seed) {
    // D changes of arguments due at the next tick and F = 4D queued for tick 100,
    // the last of which pauses. Admitting the tick charges each due event, the
    // event queue's moves and the argument queue's moves: at least D + 2(D + F).
    // One pass over each queue stays under 32 + 4(D + F).
    for due in [64, 512usize] {
        let mut s = seeded(seed);
        let future = 4 * due;
        for at in 0..future {
            let paused = at + 1 == future;
            s.input(InputEvent {
                at: Tick(100),
                player: Player(0),
                kind: InputKind::Arguments(exact_game_data::encode(&Args { paused })),
            })
            .unwrap();
        }
        for _ in 0..due {
            pause(&mut s, false);
        }
        let before = s.input_work().1;
        s.step(1);
        let visits = s.input_work().1 - before;
        let queued = due + future;
        let bound = 32 + 4 * queued;
        eprintln!("arguments D={due} F={future}: work={visits}, bound={bound}");
        assert!(
            visits >= due + 2 * queued,
            "admission omits the argument queue's moves"
        );
        assert!(
            visits <= bound,
            "admission shifts the argument queue once a change"
        );
        assert!(
            s.tick() == Tick(1) && !s.is_paused(),
            "a tick admitted a change queued for a later one"
        );
        s.step(200);
        assert!(
            s.tick() == Tick(100) && s.is_paused(),
            "the changes queued for tick 100 were not admitted there"
        );
    }
}
#[cfg(debug_assertions)]
#[test]
fn queued_arguments_are_admitted_in_one_pass() {
    check_argument_work(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_front_removed_arguments_are_refused() {
    assert!(std::panic::catch_unwind(|| check_argument_work(Some(
        InputFault::FrontRemovedArguments
    )))
    .is_err());
}

#[test]
fn queued_record_replays_pause_without_losing_stamps() {
    let mut live = sim();
    let _recording = live.record_inputs();
    let mut twin = sim();
    let mut cursor = 0;
    for turn in 0..12 {
        match turn {
            1 => input(&mut live, InputKind::Pressed("jump".into())),
            2 => pause(&mut live, true),
            3 => input(&mut live, InputKind::Released("jump".into())),
            4 => live.send("note", 7u32).unwrap(),
            5 => {
                live.input(InputEvent {
                    at: Tick(20),
                    player: Player(1),
                    kind: InputKind::Pressed("future".into()),
                })
                .unwrap();
            }
            7 => pause(&mut live, false),
            _ => {}
        }
        for (queued_at, e) in &live.inputs_queued(cursor).unwrap() {
            assert_eq!(*queued_at, twin.tick());
            twin.input(e.clone()).unwrap();
        }
        cursor = live.input_cursor();
        live.advance(1, &Settings::default());
        twin.advance(1, &Settings::default());
        assert_eq!(live.hash(), twin.hash());
    }
    assert_eq!(cursor, 6);
    assert_eq!(live.inputs_queued(0).unwrap()[4].1.at, Tick(20));
}

#[test]
fn a_hundred_independent_stream_interleavings_preserve_each_stream_order() {
    let mut expected = None;
    for order in 0..100u64 {
        let mut state = order + 1;
        let mut streams: Vec<_> = (0..8)
            .map(|i| {
                vec![
                    InputKind::Released(format!("a{i}")),
                    InputKind::Pressed(format!("a{i}")),
                ]
            })
            .collect();
        let mut s = sim();
        pause(&mut s, true);
        while streams.iter().any(|x| !x.is_empty()) {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let i = (state >> 32) as usize % streams.len();
            if let Some(kind) = streams[i].pop() {
                s.input(InputEvent {
                    at: s.tick(),
                    player: Player((i % 2) as u8),
                    kind,
                })
                .unwrap();
            }
        }
        pause(&mut s, false);
        s.step(1);
        let hash = s.hash();
        assert_eq!(*expected.get_or_insert(hash), hash);
    }
}

#[derive(Clone, Default, Data)]
struct PointerLog {
    #[data(owned)]
    phases: Vec<u8>,
}
mod pointer_game {
    use super::*;
    components! { resources: [PointerLog] }
    pub struct PointerGame;
    impl Game for PointerGame {
        type Args = Args;
        fn registration() -> Registration {
            Registration::new().list(list()).pause("paused")
        }
        fn setup(w: &mut World, _: &Args) {
            w.insert_resource(PointerLog::default());
        }
        fn tick(w: &mut World, i: &Input, _: &Args) {
            w.resource_mut::<PointerLog>().phases = i
                .player(Player(0))
                .pointers()
                .map(|p| {
                    p.view as u8 * 4
                        + match p.phase {
                            PointerPhase::Down => 0,
                            PointerPhase::Move => 1,
                            PointerPhase::Up => 2,
                            PointerPhase::Cancel => 3,
                        }
                })
                .collect();
        }
    }
}
fn pointer(s: &mut Sim, view: u32, phase: PointerPhase) {
    input(
        s,
        InputKind::Pointer(Pointer {
            position: [1, 2],
            view_size: [64, 64],
            view,
            phase,
            ray: None,
        }),
    );
}
fn check_pause_owns_no_new_pointer_contact_even_across_save_and_checkpoint(seed: Seed) {
    let mut s =
        Sim::new::<pointer_game::PointerGame>(Args::default(), 0, Identity::default()).unwrap();
    #[cfg(debug_assertions)]
    if let Some(f) = seed {
        s.inject_input_fault(f);
    }
    #[cfg(not(debug_assertions))]
    let _ = seed;
    pointer(&mut s, 0, PointerPhase::Down);
    s.step(1);
    pause(&mut s, true);
    pointer(&mut s, 0, PointerPhase::Up);
    pointer(&mut s, 1, PointerPhase::Down);
    pause(&mut s, false);
    s.step(1);
    assert_eq!(s.world().resource::<PointerLog>().phases, [2]);
    let mut loaded = Sim::load::<pointer_game::PointerGame>(&s.save()).unwrap();
    let mut opened = s.checkpoint().open();
    for sim in [&mut s, &mut loaded, &mut opened] {
        pointer(sim, 1, PointerPhase::Move);
        sim.step(1);
        assert!(sim.world().resource::<PointerLog>().phases.is_empty());
        pointer(sim, 1, PointerPhase::Up);
        sim.step(1);
        assert!(sim.world().resource::<PointerLog>().phases.is_empty());
        pointer(sim, 1, PointerPhase::Down);
        sim.step(1);
        assert_eq!(sim.world().resource::<PointerLog>().phases, [4]);
    }
    assert_eq!(s.hash(), loaded.hash());
    assert_eq!(s.hash(), opened.hash());
}

struct Panicking;
impl Game for Panicking {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().pause("paused")
    }
    fn setup(_: &mut World, _: &Args) {}
    fn tick(_: &mut World, input: &Input, _: &Args) {
        input.player(Player(0)).consume("jump");
        panic!("tick failed");
    }
}
#[test]
fn pause_owns_no_new_pointer_contact_even_across_save_and_checkpoint() {
    check_pause_owns_no_new_pointer_contact_even_across_save_and_checkpoint(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_pause_owns_no_new_pointer_contact_even_across_save_and_checkpoint_is_refused() {
    assert!(std::panic::catch_unwind(|| {
        check_pause_owns_no_new_pointer_contact_even_across_save_and_checkpoint(Some(
            InputFault::FoldOwnsContacts,
        ))
    })
    .is_err());
}

#[test]
fn tick_panic_blocks_pause_input_and_saved_state_access() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut s = Sim::new::<Panicking>(Args::default(), 0, Identity::default()).unwrap();
    let checkpoint = s.checkpoint();
    input(&mut s, InputKind::Pressed("jump".into()));
    assert!(catch_unwind(AssertUnwindSafe(|| s.step(1))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| s.is_paused())).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| s.send("note", 1u32))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| s.hash())).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| s.save())).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| s.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Released("jump".into())
    })))
    .is_err());
    assert_eq!(checkpoint.open().tick(), Tick(0));
}

fn check_fold_orders_pointer_streams_by_player_and_view(seed: Seed) {
    let mut hashes = vec![];
    for order in [[0, 2], [2, 0]] {
        let mut s =
            Sim::new::<pointer_game::PointerGame>(Args::default(), 0, Identity::default()).unwrap();
        #[cfg(debug_assertions)]
        if let Some(f) = seed {
            s.inject_input_fault(f);
        }
        #[cfg(not(debug_assertions))]
        let _ = seed;
        pointer(&mut s, 0, PointerPhase::Down);
        pointer(&mut s, 2, PointerPhase::Down);
        s.step(1);
        pause(&mut s, true);
        for view in order {
            pointer(
                &mut s,
                view,
                if view == 0 {
                    PointerPhase::Up
                } else {
                    PointerPhase::Cancel
                },
            );
        }
        pause(&mut s, false);
        s.step(1);
        hashes.push(s.hash());
    }
    assert_eq!(
        hashes[0], hashes[1],
        "pointer stream interleaving changed the fold"
    );
}

#[test]
fn fold_orders_pointer_streams_by_player_and_view() {
    check_fold_orders_pointer_streams_by_player_and_view(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_fold_orders_pointer_streams_by_player_and_view_is_refused() {
    assert!(
        std::panic::catch_unwind(
            || check_fold_orders_pointer_streams_by_player_and_view(Some(
                InputFault::FoldStreamOrder
            ))
        )
        .is_err()
    );
}

#[test]
fn previous_buffered_save_loads_and_continues() {
    let bytes = fixture_bytes(include_str!("fixtures/input-v4.hex.txt"));
    let mut loaded = Sim::load::<GameWithPause>(&bytes).expect("buffered version 4 save refused");
    let mut twin = sim();
    input(&mut twin, InputKind::Pressed("jump".into()));
    twin.step(1);
    assert_eq!(loaded.hash(), twin.hash());
    loaded.step(1);
    twin.step(1);
    assert!(loaded.world().resource::<Observed>().buffered);
    assert_eq!(loaded.hash(), twin.hash());
}

fn check_same_stream_queue_order(seed: Seed) {
    for reverse in [false, true] {
        let mut s = seeded(seed);
        pause(&mut s, true);
        let mut events = [
            InputKind::Pressed("jump".into()),
            InputKind::Released("jump".into()),
            InputKind::Axis("move".into(), [1.0, 0.0]),
            InputKind::Axis("move".into(), [0.0, 0.0]),
        ];
        if reverse {
            events.reverse();
        }
        for e in events {
            input(&mut s, e);
        }
        pause(&mut s, false);
        s.step(1);
        let w = s.world();
        let observed = w.resource::<Observed>();
        assert_eq!(observed.held, reverse, "action stream lost queue order");
        assert_eq!(
            observed.axis,
            [f32::from(reverse), 0.0],
            "axis stream lost queue order"
        );
        assert!(!observed.pressed && !observed.released && !observed.buffered);
    }
}
#[test]
fn same_stream_events_apply_in_queue_order() {
    check_same_stream_queue_order(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_reversed_stream_is_refused() {
    assert!(
        std::panic::catch_unwind(|| check_same_stream_queue_order(Some(InputFault::ReverseStream)))
            .is_err()
    );
}
