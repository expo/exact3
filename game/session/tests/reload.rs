//! Hostless acceptance checks for `LLP 1183.009` Laws 3, 5, 6, 12, 13 and `LLP 1229` D4 Slice 1:
//! save-first staged adoption, zero premature delivery, lazy 1-tick CoW fork probing with settled
//! `held_moves`, paused-world probing, zero-row schema evolution classification, held-input
//! reconciliation, supplied-content carry, recorder capsule boundary handoff, and W1 seeded faults.

use exact_game_core::data::refusal::Fragment;
use exact_game_core::{
    components, data, AdoptOutcome, Component, CueKind, Data, ForkBudget, Game, Identity, Input,
    InputEvent, InputKind, Outbound, Player, Pointer, PointerPhase, Present, Read, Registration,
    Settings, Sim, Tick, ViewTick, World,
};
use exact_game_drift::{Args as DriftArgs, Drift, SEED as DRIFT_SEED};
use exact_game_replay::{Error as ReplayError, History, Replay};
#[cfg(debug_assertions)]
use exact_game_session::ReloadSeed;
use exact_game_session::{split_with_content, Entry, Origin, Reader, Session, Tape};

const PING: CueKind = CueKind::named("reload.ping");
const ID_A: Identity = Identity {
    logic: 0x1229_0001,
    content: 0x1229_0002,
};
const ID_B: Identity = Identity {
    logic: 0x1229_0099,
    content: 0x1229_0002,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
struct Counter {
    ticks: u32,
    held_moves: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
struct PauseArgs {
    paused: bool,
    emit_each_tick: bool,
}

mod base_list {
    use super::*;
    components! {
        saved: [Counter],
        cues: [PING],
    }
}

mod v1_tag {
    use super::*;
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
    pub struct OptionalTag {
        pub value: u32,
    }
    components! {
        saved: [OptionalTag],
    }
}

mod v2_tag {
    use super::*;
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
    pub struct OptionalTag {
        pub value: u32,
        #[data(default)]
        pub extra: u32,
    }
    components! {
        saved: [OptionalTag],
    }
}

struct EmittingGame;

impl Game for EmittingGame {
    type Args = PauseArgs;
    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .pause("paused")
            .list(base_list::list())
            .list(v1_tag::list())
    }
    fn setup(w: &mut World, _: &PauseArgs) {
        w.spawn((Counter::default(),));
    }
    fn tick(w: &mut World, input: &Input, args: &PauseArgs) {
        let moves = input
            .player(Player(0))
            .pointers()
            .filter(|p| p.phase == PointerPhase::Move)
            .count() as u32;
        w.query::<&mut Counter>().for_each(|mut c| {
            c.ticks += 1;
            c.held_moves += moves;
        });
        if args.emit_each_tick {
            w.emit("tick", w.tick().0);
            w.cue(PING, None, w.tick().0);
        }
    }
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, _: &mut ViewTick) {}
}

struct EmittingGameV2;

impl Game for EmittingGameV2 {
    type Args = PauseArgs;
    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .pause("paused")
            .list(base_list::list())
            .list(v2_tag::list())
    }
    fn setup(w: &mut World, _: &PauseArgs) {
        w.spawn((Counter::default(),));
    }
    fn tick(w: &mut World, input: &Input, args: &PauseArgs) {
        EmittingGame::tick(w, input, args);
    }
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, _: &mut ViewTick) {}
}

struct PanickingSetupGame;

impl Game for PanickingSetupGame {
    type Args = PauseArgs;
    fn registration() -> Registration {
        EmittingGame::registration()
    }
    fn setup(_: &mut World, _: &PauseArgs) {
        panic!("setup must never run on save-first adopt");
    }
    fn tick(w: &mut World, input: &Input, args: &PauseArgs) {
        EmittingGame::tick(w, input, args);
    }
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, _: &mut ViewTick) {}
}

mod pack_list {
    use super::*;
    #[derive(Clone, Debug, Default, PartialEq, Eq, Data)]
    pub struct PackRes {
        #[data(owned)]
        pub label: String,
    }
    components! {
        resources: [PackRes],
    }
}

struct SuppliedGame;

impl Game for SuppliedGame {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .hz(60)
            .list(base_list::list())
            .list(pack_list::list())
            .supplied::<pack_list::PackRes>(|val, _| Ok(val))
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((Counter::default(),));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        w.query::<&mut Counter>().for_each(|mut c| c.ticks += 1);
    }
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, _: &mut ViewTick) {}
}

struct Taped(History);

impl Tape for Taped {
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment> {
        self.0.input(sim, event).map_err(ReplayError::into_fragment)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.before(sim).map_err(ReplayError::into_fragment)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.after(sim).map_err(ReplayError::into_fragment)
    }
    fn detach(&mut self, sim: Option<&Sim>) {
        self.0.detach(sim);
    }
    fn attach(&mut self, sim: &Sim) -> Result<(), Fragment> {
        self.0.attach(sim).map_err(ReplayError::into_fragment)
    }
}

fn drift_origin() -> Origin {
    Origin::of::<Drift>(
        ID_A,
        data::encode(&DriftArgs::default()),
        DRIFT_SEED,
        |_| {},
    )
}

fn emitting_origin(args: PauseArgs) -> Origin {
    Origin::of::<EmittingGame>(ID_A, data::encode(&args), 7, |_| {})
}

fn panic_setup_origin(args: PauseArgs) -> Origin {
    Origin::of::<PanickingSetupGame>(ID_A, data::encode(&args), 7, |_| {})
}

fn default_budget() -> ForkBudget {
    ForkBudget {
        ticks: 4,
        bytes: 4 * 1024 * 1024,
    }
}

fn take_entries(session: &mut Session, reader: &mut Reader) -> Vec<Entry> {
    let mut out = Vec::new();
    session
        .take(reader, &mut |_, unread| {
            out.extend(unread.entries.iter().cloned());
        })
        .unwrap();
    out
}

#[test]
fn carry_is_exact_and_setup_never_runs_on_adopt() {
    for hold_tick in [0u64, 1, 60] {
        let mut live = Session::new(1, 0);
        let args = PauseArgs {
            paused: false,
            emit_each_tick: false,
        };
        live.make(|| Ok(emitting_origin(args))).unwrap();
        if hold_tick > 0 {
            live.advance(hold_tick).unwrap();
        }
        let hold_hash = live.hash().unwrap();
        let save = live.save().unwrap();

        // Adopt into a game whose `setup` panics: save-first load must succeed without running `setup`.
        let mut candidate = Session::new(2, 1);
        let outcome = candidate
            .adopt_staged(|| Ok(panic_setup_origin(args)), &save, None, true)
            .unwrap();
        assert_eq!(outcome, AdoptOutcome::Continued);
        assert!(candidate.is_staged());
        assert_eq!(candidate.hash().unwrap(), hold_hash);

        let probe = candidate.probe_fork(default_budget()).unwrap();
        assert!(!probe.paused);
        assert_eq!(probe.ticks_run, 1);
        // Live staged world must not have stepped.
        assert_eq!(candidate.hash().unwrap(), hold_hash);

        candidate.commit_staged().unwrap();
        assert!(!candidate.is_staged());
        for _ in 0..30 {
            live.advance(1).unwrap();
            candidate.advance(1).unwrap();
            assert_eq!(candidate.hash().unwrap(), live.hash().unwrap());
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_setup_before_load_is_refused() {
    let args = PauseArgs::default();
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    let save = live.save().unwrap();

    let mut candidate = Session::new(2, 1);
    candidate.set_reload_seed(Some(ReloadSeed::SetupBeforeLoad));
    let err = candidate
        .adopt_staged(|| Ok(panic_setup_origin(args)), &save, None, true)
        .unwrap_err();
    assert!(
        err.sentence.contains("setup must never run"),
        "expected seeded setup panic, got: {}",
        err.sentence
    );
    assert!(candidate.poisoned());
}

#[test]
fn staged_delivery_holds_outbox_until_commit_and_delivers_once() {
    let args = PauseArgs {
        paused: false,
        emit_each_tick: true,
    };
    let mut live = Session::new(1, 0);
    // No reader on `live`, so tick 1's message/cue stay in `sim.outbox` when saved.
    live.make(|| Ok(emitting_origin(args))).unwrap();
    live.advance(1).unwrap();
    let save = live.save().unwrap();

    let mut candidate = Session::new(2, 1);
    let mut reader = candidate.reader();
    let outcome = candidate
        .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
        .unwrap();
    assert_eq!(outcome, AdoptOutcome::Continued);

    // Nothing may leave while staged, and discard_confirmed must be a no-op.
    candidate.discard_confirmed().unwrap();
    assert!(
        take_entries(&mut candidate, &mut reader).is_empty(),
        "staged adopt must deliver nothing"
    );

    // Advance / live / advance_timed must be refused while staged.
    assert_eq!(candidate.advance(1).unwrap_err().code(), "E0197");
    assert_eq!(candidate.advance_timed(1).unwrap_err().code(), "E0197");
    assert_eq!(candidate.live(100_000_000).unwrap_err().code(), "E0197");

    // Commit delivers the held tick-1 message and cue exactly once.
    candidate.commit_staged().unwrap();
    let committed = take_entries(&mut candidate, &mut reader);
    let msgs = committed
        .iter()
        .filter(|e| {
            matches!(
                e,
                Entry::Out {
                    out: Outbound::Message(_),
                    ..
                }
            )
        })
        .count();
    let cues = committed
        .iter()
        .filter(|e| {
            matches!(
                e,
                Entry::Out {
                    out: Outbound::Cue(_),
                    ..
                }
            )
        })
        .count();
    assert_eq!(msgs, 1, "held message must deliver once at commit");
    assert_eq!(cues, 1, "held cue must deliver once at commit");

    // A second take sees nothing more until the next tick.
    assert!(take_entries(&mut candidate, &mut reader).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn seeded_deliver_while_staged_is_detected() {
    let args = PauseArgs {
        paused: false,
        emit_each_tick: true,
    };
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    live.advance(1).unwrap();
    let save = live.save().unwrap();

    let mut candidate = Session::new(2, 1);
    let mut reader = candidate.reader();
    candidate.set_reload_seed(Some(ReloadSeed::DeliverWhileStaged));
    candidate
        .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
        .unwrap();
    assert!(
        !take_entries(&mut candidate, &mut reader).is_empty(),
        "seeded DeliverWhileStaged should emit prematurely so Law 5 catches it"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_probe_on_live_world_is_detected() {
    let args = PauseArgs::default();
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    let save = live.save().unwrap();
    let hold_hash = live.hash().unwrap();

    let mut candidate = Session::new(2, 1);
    candidate.set_reload_seed(Some(ReloadSeed::ProbeOnLiveWorld));
    candidate
        .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
        .unwrap();
    candidate.probe_fork(default_budget()).unwrap();
    assert_ne!(
        candidate.hash().unwrap(),
        hold_hash,
        "seeded ProbeOnLiveWorld mutates live staged world"
    );
}

#[test]
fn paused_world_probe_runs_zero_ticks_and_keeps_pause() {
    let args = PauseArgs {
        paused: true,
        emit_each_tick: false,
    };
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    let save = live.save().unwrap();
    let hold_hash = live.hash().unwrap();

    let mut candidate = Session::new(2, 1);
    candidate
        .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
        .unwrap();
    let probe = candidate.probe_fork(default_budget()).unwrap();
    assert!(probe.paused);
    assert_eq!(probe.ticks_run, 0);
    assert_eq!(probe.hash, hold_hash);
    assert!(candidate.take_fork_save().is_err());

    #[cfg(debug_assertions)]
    {
        let mut seeded = Session::new(3, 2);
        seeded.set_reload_seed(Some(ReloadSeed::ProbeReportsUnpaused));
        seeded
            .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
            .unwrap();
        let bad = seeded.probe_fork(default_budget()).unwrap();
        assert_eq!(bad.ticks_run, 1);
        assert!(!bad.paused);
    }
}

#[test]
fn probe_fork_settles_held_moves_identically_to_live_advance() {
    let args = PauseArgs::default();
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    let down = Pointer {
        position: [10 * 64, 10 * 64],
        view_size: [200 * 64, 200 * 64],
        view: 0,
        phase: PointerPhase::Down,
        ray: None,
    };
    let moved = Pointer {
        position: [40 * 64, 15 * 64],
        phase: PointerPhase::Move,
        ..down
    };
    live.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pointer(down),
    })
    .unwrap();
    live.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pointer(moved),
    })
    .unwrap();
    let save = live.save().unwrap();

    // Advance live by 1 tick to see ground-truth settled hash.
    live.advance(1).unwrap();
    let live_next_hash = live.hash().unwrap();

    // Candidate probe_fork must settle the saved held move and match live_next_hash bit-for-bit.
    let mut candidate = Session::new(2, 1);
    candidate
        .adopt_staged(|| Ok(emitting_origin(args)), &save, None, true)
        .unwrap();
    let probe = candidate.probe_fork(default_budget()).unwrap();
    assert_eq!(probe.ticks_run, 1);
    assert_eq!(probe.hash, live_next_hash);
    let fork_save = candidate.take_fork_save().unwrap();
    assert!(!fork_save.is_empty());
    // Consumed fork cannot be taken twice.
    assert!(candidate.take_fork_save().is_err());
}

#[test]
fn zero_row_schema_evolution_is_classified_as_restored_not_continued() {
    let args = PauseArgs::default();
    let mut v1 = Session::new(1, 0);
    v1.make(|| Ok(emitting_origin(args))).unwrap();
    // OptionalTag has ZERO rows on any entity.
    let save = v1.save().unwrap();

    let mut v2 = Session::new(2, 1);
    let origin_v2 = Origin::of::<EmittingGameV2>(ID_A, data::encode(&args), 7, |_| {});
    let outcome = v2
        .adopt_staged(|| Ok(origin_v2), &save, None, true)
        .unwrap();
    assert!(
        matches!(outcome, AdoptOutcome::Restored(_)),
        "expected Restored for zero-row schema evolution, got: {outcome:?}"
    );
}

#[test]
fn incompatible_identity_restarts_when_allowed_and_refuses_when_disallowed() {
    let args = PauseArgs::default();
    let mut live = Session::new(1, 0);
    live.make(|| Ok(emitting_origin(args))).unwrap();
    live.advance(5).unwrap();
    let save = live.save().unwrap();

    // allow_restart = false (O9 witness instance): must fail cleanly.
    let mut witness = Session::new(2, 1);
    let other_origin = || {
        Ok(Origin::of::<EmittingGame>(
            ID_B,
            data::encode(&args),
            7,
            |_| {},
        ))
    };
    let err = witness
        .adopt_staged(other_origin, &save, None, false)
        .unwrap_err();
    assert_eq!(err.code(), "E0198");

    // allow_restart = true (O8 candidate): must restage at tick 0 as Restarted.
    let mut candidate = Session::new(3, 2);
    let outcome = candidate
        .adopt_staged(other_origin, &save, None, true)
        .unwrap();
    assert!(
        matches!(outcome, AdoptOutcome::Restarted(ref why) if why.contains("does not match")),
        "expected Restarted with identity mismatch reason, got: {outcome:?}"
    );
    assert_eq!(candidate.next_tick(), Some(Tick(0)));
}

#[test]
fn reconcile_actions_and_tape_boundary_follow_o12_and_o16() {
    let mut live = Session::new(1, 0);
    live.make(|| Ok(drift_origin())).unwrap();
    let tick0 = live.next_tick().unwrap();
    live.input(InputEvent {
        at: tick0,
        player: Player(0),
        kind: InputKind::Pressed("left".into()),
    })
    .unwrap();
    live.input(InputEvent {
        at: tick0,
        player: Player(0),
        kind: InputKind::Pressed("right".into()),
    })
    .unwrap();
    live.advance(2).unwrap();
    let save = live.save().unwrap();

    let mut candidate = Session::new(2, 1);
    let outcome = candidate
        .adopt_staged(|| Ok(drift_origin()), &save, None, true)
        .unwrap();
    assert_eq!(outcome, AdoptOutcome::Continued);
    let _probe = candidate.probe_fork(default_budget()).unwrap();

    // O16: Attach recorder BEFORE reconciliation on candidate's adopted world.
    candidate
        .tape(|sim| {
            let history = History::start(sim, None).map_err(ReplayError::into_fragment)?;
            Ok(Box::new(Taped(history)) as Box<dyn Tape>)
        })
        .unwrap();

    // "left" stays held across reload; "right" was released during the hold.
    candidate
        .reconcile_actions(&[(Player(0), "left".into())])
        .unwrap();
    candidate.commit_staged().unwrap();
    candidate.advance(5).unwrap();

    let holding = candidate.holding_actions().unwrap();
    assert_eq!(holding, vec![(Player(0), "left".into())]);

    // The candidate's capsule must replay cleanly to the candidate's live hash.
    let tape: Box<dyn std::any::Any> = candidate.untape().unwrap();
    let mut history = tape.downcast::<Taped>().ok().unwrap().0;
    let capsule = history.capsule().unwrap();
    let mut replay = Replay::open::<Drift>(&capsule, ID_A).unwrap();
    replay.step_to(capsule.end_tick()).unwrap();
    assert_eq!(replay.sim().hash(), candidate.hash().unwrap());

    #[cfg(debug_assertions)]
    {
        let mut skipped = Session::new(3, 2);
        skipped.set_reload_seed(Some(ReloadSeed::ReconcileSkipsRelease));
        skipped
            .adopt_staged(|| Ok(drift_origin()), &save, None, true)
            .unwrap();
        skipped
            .reconcile_actions(&[(Player(0), "left".into())])
            .unwrap();
        skipped.commit_staged().unwrap();
        skipped.advance(1).unwrap();
        let still = skipped.holding_actions().unwrap();
        assert!(
            still.iter().any(|(_, a)| a == "right"),
            "seeded ReconcileSkipsRelease leaves released action stuck"
        );
    }
}

#[test]
fn supplied_content_round_trips_through_split_and_adopt_staged() {
    let mut start = data::Writer::new();
    start.len(1);
    start.u64(<pack_list::PackRes as Component>::ID);
    start.bytes(&data::encode(&pack_list::PackRes {
        label: "hello-world".into(),
    }));
    let start_bytes = start.into_bytes();

    let origin = || {
        Ok(Origin::supplied::<SuppliedGame>(
            ID_A,
            start_bytes.clone(),
            1,
            |_| {},
        ))
    };
    let mut live = Session::new(1, 0);
    live.make(origin).unwrap();
    live.advance(3).unwrap();
    let blob = live.save_whole().unwrap();
    let hold_hash = live.hash().unwrap();

    let (bare_save, content) = split_with_content(&blob).unwrap();
    assert!(content.is_some());
    let mut candidate = Session::new(2, 1);
    let outcome = candidate
        .adopt_staged(origin, bare_save, content.as_ref(), true)
        .unwrap();
    assert_eq!(outcome, AdoptOutcome::Continued);
    assert_eq!(candidate.hash().unwrap(), hold_hash);

    // Bare save without content table splits cleanly to (save, None).
    let raw_save = live.save().unwrap();
    let (raw_out, raw_content) = split_with_content(&raw_save).unwrap();
    assert_eq!(raw_out, raw_save.as_slice());
    assert!(raw_content.is_none());
}

#[test]
fn load_clears_stale_resume_and_probe_fork_and_adopt_staged_forwards_capabilities() {
    use exact_gpu_device::Capabilities;

    // 1. Session::load must clear pending resume_live releases and any kept probe_fork.
    let mut s1 = Session::new(1, 0);
    s1.make(|| Ok(drift_origin())).unwrap();
    s1.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pressed("left".into()),
    })
    .unwrap();
    s1.advance(1).unwrap();
    let save1 = s1.save().unwrap();

    let mut s2 = Session::new(2, 1);
    s2.make(|| Ok(drift_origin())).unwrap();
    s2.input(InputEvent {
        at: Tick(0),
        player: Player(0),
        kind: InputKind::Pressed("left".into()),
    })
    .unwrap();
    s2.advance(1).unwrap();
    let save2 = s2.save().unwrap();

    let mut live = Session::new(3, 2);
    live.make(|| Ok(drift_origin())).unwrap();
    live.load(&save1).unwrap();
    live.resume_live().unwrap();
    live.probe_fork(default_budget()).unwrap();
    // Loading save2 must clear both save1's pending resume_live and save1's probe_fork.
    live.load(&save2).unwrap();
    assert_eq!(live.take_fork_save().unwrap_err().code(), "E0200");
    live.advance(1).unwrap();
    assert_eq!(
        live.holding_actions().unwrap(),
        vec![(Player(0), "left".into())],
        "save2's held control must not be released by save1's stale resume_live"
    );

    // 2. Session::adopt_staged must forward self.capabilities into Renderer::new.
    let caps = Capabilities::BASE_INSTANCE | Capabilities::TEXTURE_COMPRESSION_ASTC;
    fn check_caps(r: &mut exact_game_render_core::Renderer) {
        let expected = Capabilities::BASE_INSTANCE | Capabilities::TEXTURE_COMPRESSION_ASTC;
        assert_eq!(
            r.capabilities(),
            expected,
            "adopt_staged must forward Session::capabilities into Renderer::new"
        );
    }
    let origin = || {
        Ok(Origin::of::<Drift>(
            ID_A,
            data::encode(&DriftArgs::default()),
            DRIFT_SEED,
            check_caps,
        ))
    };
    let mut staged = Session::new(4, 3);
    staged.set_capabilities(caps);
    staged.adopt_staged(origin, &save1, None, true).unwrap();
}
