//! One admission rule for a pointer, taped or not (LLP 1183.008.000 W2): a session admits
//! each contact's down, up, cancel and last move in a tick, and before that move the
//! farthest from where it went down when that is farther, holds a move while it is
//! paused, and hands its tape what it admitted. A tape is replaced and removed without
//! losing input or breaking the session; one installed after input was queued records it;
//! a capsule that supplies the inputs suspends the devices. Each check with its seeds.
use exact_game_core::data::refusal::Fragment;
use exact_game_core::{components, data, Data, Game, Identity, Input, InputEvent, InputKind};
use exact_game_core::{Player, Pointer, PointerPhase, Read, Registration, Sim, Tick, World};
use exact_game_replay::{Capsule, Error, History, Policy, Recorder, Replay, Supply};
use exact_game_session::{Bindings, DeviceEvent, Origin, Seed, Session, Tape};

#[path = "admit/transaction.rs"]
mod transaction;

#[derive(Clone, Copy, Default, Data)]
struct Trail(u64);
components! { resources: [Trail] }

#[derive(Clone, Copy, Default, Data)]
struct Args {
    paused: bool,
}

/// A game that folds every pointer event and press it admits into its saved state, so a
/// move admitted or not changes its hash.
struct Trails;
impl Game for Trails {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("paused")
    }
    fn setup(w: &mut World, _: &Args) {
        w.insert_resource(Trail(0));
    }
    fn tick(w: &mut World, input: &Input, _: &Args) {
        let mut seen = w.resource::<Trail>().0;
        let mix = |s: u64, v: u64| s.rotate_left(7) ^ v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for p in input.player(Player(0)).pointers() {
            let v = (p.position[0] as u64) ^ u64::from(p.view) << 32 ^ (p.phase as u64) << 48;
            seen = mix(seen, v.wrapping_add(1));
        }
        if input.player(Player(0)).pressed("jump") {
            seen = mix(seen, 7);
        }
        w.resource_mut::<Trail>().0 = seen;
    }
    fn present(_: &Read, _: &mut exact_game_core::Present, _: &exact_game_core::Settings) {}
}

/// A history, joined to the session's tape.
struct Taped(History);
impl Tape for Taped {
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment> {
        self.0.input(sim, event).map_err(Error::into_fragment)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.before(sim).map_err(Error::into_fragment)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.after(sim).map_err(Error::into_fragment)
    }
    fn detach(&mut self, sim: Option<&Sim>) {
        self.0.detach(sim);
    }
    fn attach(&mut self, sim: &Sim) -> Result<(), Fragment> {
        self.0.attach(sim).map_err(Error::into_fragment)
    }
}

fn history(sim: &mut Sim) -> Result<Box<dyn Tape>, Fragment> {
    let history = History::start(sim, None).map_err(Error::into_fragment)?;
    Ok(Box::new(Taped(history)))
}

fn session(seed: Option<Seed>) -> Session {
    let mut session = Session::new(1, 0);
    session.seed = seed;
    let args = data::encode(&Args::default());
    let origin = || Ok(Origin::of::<Trails>(Identity::default(), args, 5, |_| {}));
    session.make(origin).unwrap();
    session
}

/// The history a session's tape holds, taken away.
fn untaped(session: &mut Session) -> Result<History, String> {
    let tape: Box<dyn std::any::Any> = session.untape().ok_or("no tape")?;
    Ok(tape.downcast::<Taped>().map_err(|_| "another tape")?.0)
}

/// A capsule replayed from its start to its end: the world's hash there.
fn replayed(capsule: &Capsule) -> Result<u64, String> {
    let read = Capsule::decode(&capsule.encode()).map_err(|e| e.to_string())?;
    let mut replay =
        Replay::open::<Trails>(&read, Identity::default()).map_err(|e| e.to_string())?;
    replay.step_to(read.end_tick()).map_err(|e| e.to_string())?;
    Ok(replay.sim().hash())
}

fn pointer(at: u64, view: u32, phase: PointerPhase, x: i32) -> InputEvent {
    let p = Pointer {
        position: [x, 0],
        view_size: [64, 64],
        view,
        phase,
        ray: None,
    };
    let (at, player) = (Tick(at), Player(0));
    let kind = InputKind::Pointer(p);
    InputEvent { at, player, kind }
}

fn pause(at: u64, paused: bool) -> InputEvent {
    let kind = InputKind::Arguments(data::encode(&Args { paused }));
    InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    }
}

/// A turn of a script: events for the tick that runs next, then an advance of this many.
type Turn = (Vec<(u32, PointerPhase, i32)>, Option<bool>, u64);

/// The script run on a session, taped or not: the world's hash after each turn, and for a
/// taped one the pointer events its capsule stores.
fn run(
    script: &[Turn],
    taped: bool,
    seed: Option<Seed>,
) -> Result<(Vec<u64>, Vec<InputEvent>), String> {
    let mut session = session(seed);
    if taped {
        session.tape(history)?;
    }
    let mut hashes = vec![];
    for (events, paused, n) in script {
        let next = session.next_tick().ok_or("no world")?.0;
        for &(view, phase, x) in events {
            session.input(pointer(next, view, phase, x))?;
        }
        if let Some(paused) = paused {
            session.input(pause(next, *paused))?;
        }
        session.advance(*n)?;
        hashes.push(session.hash()?);
    }
    if !taped {
        return Ok((hashes, vec![]));
    }
    let capsule = untaped(&mut session)?
        .capsule()
        .map_err(|e| e.to_string())?;
    if replayed(&capsule)? != session.hash()? {
        return Err("the capsule replays to another hash".into());
    }
    let stored = capsule.records().iter().flat_map(|r| &r.frames);
    let stored = stored.flat_map(|f| f.events().iter().cloned());
    let stored = stored.filter(|e| matches!(e.kind, InputKind::Pointer(_)));
    Ok((hashes, stored.collect()))
}

use PointerPhase::{Cancel, Down, Move, Up};

/// Two contacts; a move in a view with no contact, which is queued and which no tick
/// admits; a cancel with a move before and after it in one tick; a down on another contact between two moves of the first; a pause held
/// across three moves.
/// A script's name, its turns, and the pointer events its tape stores, each by tick, view,
/// phase and position.
type Script = (&'static str, Vec<Turn>, Vec<(u64, u32, PointerPhase, i32)>);

fn scripts() -> Vec<Script> {
    vec![
        (
            "two contacts",
            vec![
                (
                    vec![
                        (0, Down, 1),
                        (0, Move, 2),
                        (1, Down, 3),
                        (0, Move, 4),
                        (1, Move, 5),
                    ],
                    None,
                    1,
                ),
                (
                    vec![
                        (1, Move, 6),
                        (0, Move, 7),
                        (1, Move, 8),
                        (1, Up, 9),
                        (0, Move, 10),
                    ],
                    None,
                    2,
                ),
                (vec![(0, Up, 11)], None, 1),
            ],
            vec![
                (0, 0, Down, 1),
                (0, 1, Down, 3),
                (0, 0, Move, 4),
                (0, 1, Move, 5),
                (1, 1, Move, 8),
                (1, 1, Up, 9),
                (1, 0, Move, 10),
                (3, 0, Up, 11),
            ],
        ),
        (
            "a move in another view",
            vec![
                (
                    vec![(2, Move, 1), (0, Down, 2), (2, Move, 3), (0, Move, 4)],
                    None,
                    1,
                ),
                (vec![(2, Move, 5)], None, 1),
            ],
            vec![
                (0, 0, Down, 2),
                (0, 2, Move, 3),
                (0, 0, Move, 4),
                (1, 2, Move, 5),
            ],
        ),
        (
            "a cancel and a move in one tick",
            vec![
                (vec![(0, Down, 1)], None, 1),
                (
                    vec![(0, Move, 2), (0, Move, 3), (0, Cancel, 4), (0, Move, 5)],
                    None,
                    1,
                ),
                (vec![], None, 1),
            ],
            vec![
                (0, 0, Down, 1),
                (1, 0, Move, 3),
                (1, 0, Cancel, 4),
                (1, 0, Move, 5),
            ],
        ),
        (
            "a down between two moves of another contact",
            vec![(
                vec![(0, Down, 1), (0, Move, 2), (1, Down, 3), (0, Move, 4)],
                None,
                1,
            )],
            vec![(0, 0, Down, 1), (0, 1, Down, 3), (0, 0, Move, 4)],
        ),
        (
            "a pause across three moves",
            vec![
                (vec![(0, Down, 1)], Some(true), 1),
                (vec![(0, Move, 2)], None, 1),
                (vec![(0, Move, 3)], None, 2),
                (vec![(0, Move, 4)], None, 1),
                (vec![], Some(false), 1),
                (vec![(0, Up, 5)], None, 1),
            ],
            vec![(0, 0, Down, 1), (0, 0, Move, 4), (1, 0, Up, 5)],
        ),
        (
            "a contact out and back in one tick",
            vec![
                (
                    vec![(0, Down, 0), (0, Move, 900), (0, Move, 100), (0, Up, 100)],
                    None,
                    1,
                ),
                (
                    vec![
                        (0, Down, 0),
                        (0, Move, 100),
                        (0, Move, 900),
                        (0, Move, 300),
                        (0, Move, 950),
                        (0, Up, 950),
                    ],
                    None,
                    1,
                ),
            ],
            vec![
                (0, 0, Down, 0),
                (0, 0, Move, 900),
                (0, 0, Move, 100),
                (0, 0, Up, 100),
                (1, 0, Down, 0),
                (1, 0, Move, 950),
                (1, 0, Up, 950),
            ],
        ),
    ]
}

/// Each script, taped and untaped, gives equal hashes after every turn, and the tape
/// stores what is stated.
fn admitted(seed: Option<Seed>) -> Result<(), String> {
    for (name, script, stated) in scripts() {
        let (live, _) = run(&script, false, seed)?;
        let (taped, stored) = run(&script, true, seed)?;
        if live != taped {
            return Err(format!("{name}: taped and untaped hashes differ"));
        }
        let stated: Vec<_> = stated
            .into_iter()
            .map(|(at, view, phase, x)| pointer(at, view, phase, x))
            .collect();
        if stored != stated {
            return Err(format!("{name}: stored {stored:?}"));
        }
    }
    Ok(())
}

#[test]
fn a_session_admits_a_contacts_latest_and_farthest_move_a_tick_taped_or_not() {
    assert_eq!(admitted(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_contact_holding_its_latest_alone_is_refused() {
    let refused = admitted(Some(Seed::HoldLatestOnly)).unwrap_err();
    assert!(
        refused.starts_with("a contact out and back in one tick: stored"),
        "{refused}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_moves_held_only_while_taped_are_refused() {
    let refused = admitted(Some(Seed::CoalesceOnlyTaped)).unwrap_err();
    assert_eq!(refused, "two contacts: taped and untaped hashes differ");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_down_that_commits_every_contacts_move_is_refused() {
    let refused = admitted(Some(Seed::FlushEveryContact)).unwrap_err();
    assert!(refused.starts_with("two contacts: stored"), "{refused}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_moves_committed_while_paused_are_refused() {
    let refused = admitted(Some(Seed::CommitWhilePaused)).unwrap_err();
    assert!(
        refused.starts_with("a pause across three moves: stored"),
        "{refused}"
    );
}

/// A history replaced by another mid-session, and the second taken away: each capsule
/// replays to the world's hash where it ends.
fn replaced(seed: Option<Seed>) -> Result<(), String> {
    let mut session = session(seed);
    session.tape(history)?;
    session.input(pointer(0, 0, Down, 1))?;
    session.advance(3)?;
    session.input(pointer(3, 0, Move, 2))?;
    session.advance(2)?;
    let (middle, first) = (session.hash()?, session.tape(history)?);
    let first = first.ok_or("no tape replaced")? as Box<dyn std::any::Any>;
    let mut first = first.downcast::<Taped>().map_err(|_| "another tape")?.0;
    session.input(pointer(5, 0, Move, 3))?;
    session.input(pointer(5, 0, Up, 4))?;
    session.advance(4)?;
    let second = untaped(&mut session)?
        .capsule()
        .map_err(|e| e.to_string())?;
    let first = first.capsule().map_err(|e| e.to_string())?;
    match (replayed(&first)?, replayed(&second)?) == (middle, session.hash()?) {
        true => Ok(()),
        false => Err("a capsule replays to another hash".into()),
    }
}

#[test]
fn a_tape_replaced_mid_session_leaves_two_capsules_that_replay() {
    assert_eq!(replaced(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_tape_made_before_the_old_is_detached_is_refused() {
    let refused = replaced(Some(Seed::TapeBeforeDetach)).unwrap_err();
    assert!(
        refused.contains("input recording already owned"),
        "{refused}"
    );
}

/// A tape taken away with a contact's move held: the next tick admits the move, as a
/// session never taped does, and the move changes the world.
fn removed(seed: Option<Seed>) -> Result<(), String> {
    let run = |taped: bool, moved: bool| -> Result<u64, String> {
        let mut session = session(seed);
        if taped {
            session.tape(history)?;
        }
        session.input(pointer(0, 0, Down, 1))?;
        session.advance(1)?;
        if moved {
            session.input(pointer(1, 0, Move, 9))?;
        }
        if taped {
            untaped(&mut session)?;
        }
        session.advance(1)?;
        Ok(session.hash()?)
    };
    let (taped, never, unmoved) = (run(true, true)?, run(false, true)?, run(false, false)?);
    match taped == never && never != unmoved {
        true => Ok(()),
        false => Err("the held move was not admitted".into()),
    }
}

#[test]
fn a_tape_taken_away_leaves_its_held_move_to_the_next_tick() {
    assert_eq!(removed(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_held_move_dropped_with_the_tape_is_refused() {
    let refused = removed(Some(Seed::UntapeDropsHeld)).unwrap_err();
    assert_eq!(refused, "the held move was not admitted");
}

/// A capsule, joined to the session's tape as a supply of the world's inputs.
struct Supplied(Supply);
impl Tape for Supplied {
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment> {
        self.0.input(sim, event).map_err(Error::into_fragment)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.before(sim).map_err(Error::into_fragment)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.0.after(sim).map_err(Error::into_fragment)
    }
    fn detach(&mut self, _: Option<&Sim>) {}
    fn attach(&mut self, _: &Sim) -> Result<(), Fragment> {
        Ok(())
    }
    fn supplies(&self) -> bool {
        true
    }
}

fn bindings() -> Bindings {
    let mut bindings = Bindings::new();
    bindings.bind_action(Player(0), "jump", "KeyJ").unwrap();
    bindings
}

/// A capsule whose starting save holds `jump`, supplied to a session whose device rules
/// hold nothing: it replays to the recorded world's hash, every tick checked.
fn supplied(seed: Option<Seed>) -> Result<(), String> {
    let mut live = session(None);
    live.devices(bindings())?;
    live.device(DeviceEvent::Key("KeyJ".into(), true))?;
    live.advance(2)?;
    let save = live.save()?;
    live.tape(history)?;
    live.input(pointer(2, 0, Down, 1))?;
    live.advance(70)?;
    let capsule = untaped(&mut live)?.capsule().map_err(|e| e.to_string())?;
    let mut played = session(seed);
    played.load(&save)?;
    played.devices(bindings())?;
    let supply = |sim: &mut Sim| {
        let supply = Supply::new(capsule.clone(), sim).map_err(Error::into_fragment)?;
        Ok(Box::new(Supplied(supply)) as Box<dyn Tape>)
    };
    played.tape(supply)?;
    while played.next_tick() < Some(capsule.end_tick()) {
        played.advance(1)?;
    }
    match played.hash()? == live.hash()? {
        true => Ok(()),
        false => Err("the supplied world ends at another hash".into()),
    }
}

#[test]
fn a_supplied_session_suspends_its_devices() {
    assert_eq!(supplied(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_supplied_world_reconciled_with_the_devices_is_refused() {
    let refused = supplied(Some(Seed::SupplyReconciles)).unwrap_err();
    assert!(refused.contains("E0518"), "{refused}");
}

/// Input queued before a tape is installed is recorded: the capsule replays to the
/// world's hash.
fn queued_first(seed: Option<Seed>) -> Result<(), String> {
    let mut session = session(seed);
    let press = InputKind::Pressed("jump".into());
    let (at, player) = (Tick(0), Player(0));
    session.input(InputEvent {
        at,
        player,
        kind: press,
    })?;
    session.input(pointer(0, 0, Down, 3))?;
    session.tape(history)?;
    session.advance(1)?;
    let capsule = untaped(&mut session)?
        .capsule()
        .map_err(|e| e.to_string())?;
    match replayed(&capsule)? == session.hash()? {
        true => Ok(()),
        false => Err("the capsule replays to another hash".into()),
    }
}

#[test]
fn input_queued_before_a_tape_is_recorded() {
    assert_eq!(queued_first(None), Ok(()));
}

fn press(at: u64) -> InputEvent {
    let kind = InputKind::Pressed("jump".into());
    InputEvent {
        at: Tick(at),
        player: Player(0),
        kind,
    }
}

/// A replacement whose factory refuses (a claim past tick zero, E0511) leaves the tape
/// there was, holding what was given since its last tick: the press given before the
/// refusal is in its capsule, which replays to the world's hash.
fn refused_replacement(seed: Option<Seed>) -> Result<(), String> {
    let mut session = session(seed);
    session.tape(history)?;
    session.advance(1)?;
    session.input(press(1))?;
    let claim = |sim: &mut Sim| -> Result<Box<dyn Tape>, Fragment> {
        let claim = Recorder::under(sim, Policy::claim::<Trails>(None));
        Err(claim.err().expect("a claim past tick zero").into_fragment())
    };
    if session.tape(claim).is_ok() {
        return Err("a refused factory replaced the tape".into());
    }
    session.advance(1)?;
    let capsule = untaped(&mut session)?
        .capsule()
        .map_err(|e| e.to_string())?;
    match replayed(&capsule)? == session.hash()? {
        true => Ok(()),
        false => Err("the restored tape's capsule replays to another hash".into()),
    }
}

#[test]
fn a_tape_whose_replacement_is_refused_has_lost_nothing() {
    assert_eq!(refused_replacement(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_detach_that_drops_the_log_is_refused() {
    let refused = refused_replacement(Some(Seed::DetachDropsLog)).unwrap_err();
    assert_eq!(
        refused,
        "the restored tape's capsule replays to another hash"
    );
}

/// Ways a world is set aside and taken up again between a held move and the next tick.
fn through_save(s: &mut Session) -> Result<(), String> {
    let save = s.save()?;
    Ok(s.load(&save)?)
}
fn through_rewind(s: &mut Session) -> Result<(), String> {
    s.hold()?;
    s.advance(1)?;
    Ok(s.rewind()?)
}

/// Down, a tick, a move to x = 9, then a save and a load (or a hold, a tick and a rewind),
/// then a tick: the world is the one a session that went straight on reaches, and not one
/// that never moved.
fn held(seed: Option<Seed>) -> Result<(), String> {
    type Through = fn(&mut Session) -> Result<(), String>;
    let run = |through: Option<Through>, moved: bool| -> Result<u64, String> {
        let mut session = session(seed);
        session.input(pointer(0, 0, Down, 1))?;
        session.advance(1)?;
        if moved {
            session.input(pointer(1, 0, Move, 9))?;
        }
        if let Some(through) = through {
            through(&mut session)?;
        }
        session.advance(1)?;
        Ok(session.hash()?)
    };
    let (straight, unmoved) = (run(None, true)?, run(None, false)?);
    if straight == unmoved {
        return Err("the move changes nothing".into());
    }
    let ways: [(&str, Through); 2] = [("a save", through_save), ("a rewind", through_rewind)];
    for (name, through) in ways {
        if run(Some(through), true)? != straight {
            return Err(format!("{name} lost the held move"));
        }
    }
    Ok(())
}

#[test]
fn a_held_move_is_kept_through_a_save_and_a_rewind() {
    assert_eq!(held(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_held_move_dropped_at_a_save_is_refused() {
    assert_eq!(
        held(Some(Seed::SaveDropsHeld)),
        Err("a save lost the held move".into())
    );
}

/// Moves to x = 5 and to x = 9 either side of a save (and of a save and its load): the
/// tick admits the later alone, as a session that saved nothing does.
fn either_side(seed: Option<Seed>) -> Result<(), String> {
    let run = |save: bool, load: bool| -> Result<u64, String> {
        let mut session = session(seed);
        session.input(pointer(0, 0, Down, 1))?;
        session.advance(1)?;
        session.input(pointer(1, 0, Move, 5))?;
        if save {
            let bytes = session.save()?;
            if load {
                session.load(&bytes)?;
            }
        }
        session.input(pointer(1, 0, Move, 9))?;
        session.advance(1)?;
        Ok(session.hash()?)
    };
    let straight = run(false, false)?;
    for (name, load) in [("a save", false), ("a save and its load", true)] {
        if run(true, load)? != straight {
            return Err(format!("{name} let two moves into one tick"));
        }
    }
    Ok(())
}

#[test]
fn moves_either_side_of_a_save_admit_the_later() {
    assert_eq!(either_side(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_held_move_flushed_at_a_save_is_refused() {
    assert_eq!(
        either_side(Some(Seed::SaveFlushesHeld)),
        Err("a save let two moves into one tick".into())
    );
}

/// A capsule's world, loaded with a move held for its first tick, then supplied by that
/// capsule: the supply plays to the recorded world's hash.
fn held_then_supplied(seed: Option<Seed>) -> Result<(), String> {
    let mut live = session(None);
    live.input(pointer(0, 0, Down, 1))?;
    live.advance(2)?;
    let save = live.save()?;
    live.tape(history)?;
    live.input(pointer(2, 0, Move, 4))?;
    live.advance(3)?;
    let capsule = untaped(&mut live)?.capsule().map_err(|e| e.to_string())?;
    let mut played = session(seed);
    played.load(&save)?;
    played.input(pointer(2, 0, Move, 7))?;
    let supply = |sim: &mut Sim| {
        let supply = Supply::new(capsule.clone(), sim).map_err(Error::into_fragment)?;
        Ok(Box::new(Supplied(supply)) as Box<dyn Tape>)
    };
    played.tape(supply)?;
    played.advance(3)?;
    match played.hash()? == live.hash()? {
        true => Ok(()),
        false => Err("the supplied world ends at another hash".into()),
    }
}

#[test]
fn a_supply_starts_with_nothing_held() {
    assert_eq!(held_then_supplied(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_supply_given_the_held_move_is_refused() {
    let refused = held_then_supplied(Some(Seed::SupplyKeepsHeld)).unwrap_err();
    assert!(refused.contains("E0518"), "{refused}");
}

/// A tape that refuses the first move it is given, and admits everything after.
struct Balks(bool, History);
impl Tape for Balks {
    fn input(&mut self, sim: &mut Sim, event: InputEvent) -> Result<(), Fragment> {
        let moved = matches!(&event.kind, InputKind::Pointer(p) if p.phase == Move);
        if moved && !std::mem::replace(&mut self.0, true) {
            return Err(Fragment::new("balked".into(), "E0000", vec![]));
        }
        self.1.input(sim, event).map_err(Error::into_fragment)
    }
    fn before(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.1.before(sim).map_err(Error::into_fragment)
    }
    fn after(&mut self, sim: &mut Sim) -> Result<(), Fragment> {
        self.1.after(sim).map_err(Error::into_fragment)
    }
    fn detach(&mut self, sim: Option<&Sim>) {
        self.1.detach(sim);
    }
    fn attach(&mut self, sim: &Sim) -> Result<(), Fragment> {
        self.1.attach(sim).map_err(Error::into_fragment)
    }
}

/// A move given to a tape that refuses it, at the tick's commit, is held again, and the
/// latest held behind it with it (the contact went out to 900 and back to 9): the next
/// advance admits both, and the world is the one a tape that took them at once reaches.
fn put_back(seed: Option<Seed>) -> Result<(), String> {
    let run = |balks: bool| -> Result<u64, String> {
        let mut session = session(seed);
        let tape = move |sim: &mut Sim| {
            let history = History::start(sim, None).map_err(Error::into_fragment)?;
            Ok(Box::new(Balks(!balks, history)) as Box<dyn Tape>)
        };
        session.tape(tape)?;
        session.input(pointer(0, 0, Down, 1))?;
        session.advance(1)?;
        for x in [900, 9] {
            session.input(pointer(1, 0, Move, x))?;
        }
        if balks && session.advance(1).is_ok() {
            return Err("a refused move was admitted".into());
        }
        session.advance(1)?;
        Ok(session.hash()?)
    };
    match run(true)? == run(false)? {
        true => Ok(()),
        false => Err("a refused move was lost".into()),
    }
}

#[test]
fn a_move_its_tape_refuses_is_held_again() {
    assert_eq!(put_back(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_refused_move_dropped_is_refused() {
    assert_eq!(
        put_back(Some(Seed::RefusedMoveDropped)),
        Err("a refused move was lost".into())
    );
}

fn relative_axis(require_capture: bool) -> Vec<(u64, [f32; 2])> {
    let mut s = session(None);
    let mut b = bindings();
    b.bind_axis(Player(0), "look", "PointerMotion", Default::default())
        .unwrap();
    s.devices(b).unwrap();
    s.tape(history).unwrap();
    let send = |s: &mut Session, delta| {
        if require_capture {
            s.device(DeviceEvent::Motion(delta)).unwrap();
        } else {
            s.virtual_motion(delta).unwrap();
        }
    };
    send(&mut s, [1., 2.]);
    s.device(DeviceEvent::Focus(false)).unwrap();
    send(&mut s, [4., 5.]);
    s.device(DeviceEvent::Focus(true)).unwrap();
    s.device(DeviceEvent::Motion([8., 9.])).unwrap();
    for delta in [[8., -4.], [0.006, -0.006], [-5., 1.], [0.006, -0.006]] {
        send(&mut s, delta);
    }
    s.advance(0).unwrap();
    s.advance(2).unwrap();
    s.device(DeviceEvent::PointerLock(true)).unwrap();
    s.device(DeviceEvent::Motion([9., -5.])).unwrap();
    send(&mut s, [-8., 7.]);
    s.advance(2).unwrap();
    let capsule = untaped(&mut s).unwrap().capsule().unwrap();
    assert_eq!(replayed(&capsule).unwrap(), s.hash().unwrap());
    capsule
        .records()
        .iter()
        .flat_map(|r| &r.frames)
        .flat_map(|f| f.events())
        .filter_map(|e| match &e.kind {
            InputKind::Axis(name, value) if name == "look" => Some((e.at.0, *value)),
            _ => None,
        })
        .collect()
}

#[test]
fn virtual_motion_records_the_sum_and_reset_without_granting_capture() {
    let expected = [
        (0, [3.015625, 3.015625]),
        (1, [0.; 2]),
        (2, [1., -2.]),
        (3, [0.; 2]),
    ];
    assert_eq!(relative_axis(false), expected);
    assert_ne!(relative_axis(true), expected);
}

fn playback_turn(revive_grant: bool) -> bool {
    let mut s = session(None);
    let mut b = bindings();
    b.bind_axis(Player(0), "look", "PointerMotion", Default::default())
        .unwrap();
    s.devices(b).unwrap();
    s.device(DeviceEvent::PointerLock(true)).unwrap();
    s.tape(history).unwrap();
    let capsule = untaped(&mut s).unwrap().capsule().unwrap();
    s.virtual_motion([5., 1.]).unwrap();
    s.tape(|sim| {
        Ok(Box::new(Supplied(
            Supply::new(capsule, sim).map_err(Error::into_fragment)?,
        )))
    })
    .unwrap();
    s.virtual_motion([7., 0.]).unwrap();
    s.untape();
    if revive_grant {
        s.device(DeviceEvent::PointerLock(true)).unwrap();
    }
    s.device(DeviceEvent::Motion([100.0, 0.0])).unwrap();
    s.advance(1).unwrap();
    s.sim().unwrap().holding().iter().any(|e| {
        matches!(&e.kind,
        InputKind::Axis(n,v) if n == "look" && *v != [0.0;2])
    })
}
#[test]
fn detaching_playback_requires_a_fresh_grant() {
    assert!(!playback_turn(false));
}
#[cfg(debug_assertions)]
#[test]
fn reviving_the_grant_after_playback_turns_the_world() {
    assert!(playback_turn(true));
}

/// Down at 0, a tick, then out to 900 and back to 100 for the next: a save holds both
/// moves and its load gives both back, so the tick after is the one a session that went
/// straight on reaches. Once the contact is up and its tick has run, the save is as long
/// as one whose world never saw a pointer.
fn strayed_through_a_save(seed: Option<Seed>) -> Result<(), String> {
    let run = |through: bool| -> Result<(u64, usize), String> {
        let mut session = session(seed);
        session.input(pointer(0, 0, Down, 0))?;
        session.advance(1)?;
        for x in [900, 100] {
            session.input(pointer(1, 0, Move, x))?;
        }
        if through {
            let save = session.save()?;
            let mut sim = Sim::load::<Trails>(&save).map_err(|e| e.to_string())?;
            let held = sim.held_moves().clone();
            if held != [pointer(1, 0, Move, 900), pointer(1, 0, Move, 100)] {
                return Err(format!("the save held {held:?}"));
            }
            session = self::session(seed);
            session.load(&save)?;
        }
        session.input(pointer(1, 0, Move, 50))?;
        session.input(pointer(1, 0, Up, 50))?;
        session.advance(1)?;
        Ok((session.hash()?, session.save()?.len()))
    };
    let (straight, idle) = run(false)?;
    if run(true)? != (straight, idle) {
        return Err("a save and its load changed the world".into());
    }
    let mut never = session(seed);
    never.advance(2)?;
    let unmoved = never.save()?.len();
    if unmoved != idle {
        return Err(format!("an idle save is {idle} bytes, not {unmoved}"));
    }
    Ok(())
}

#[test]
fn a_contact_out_and_back_holds_both_moves_through_a_save() {
    assert_eq!(strayed_through_a_save(None), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_save_holding_the_latest_alone_is_refused() {
    let refused = strayed_through_a_save(Some(Seed::HoldLatestOnly)).unwrap_err();
    assert!(refused.starts_with("the save held ["), "{refused}");
}

#[test]
fn a_future_release_keeps_the_current_ticks_anchor() {
    let mut session = session(None);
    session.input(pointer(0, 0, Down, 0)).unwrap();
    session.advance(1).unwrap();
    session.input(pointer(2, 0, Up, 0)).unwrap();
    for x in [900, 0] {
        session.input(pointer(1, 0, Move, x)).unwrap();
    }
    let save = session.save().unwrap();
    let mut sim = Sim::load::<Trails>(&save).unwrap();
    assert_eq!(
        sim.held_moves().as_slice(),
        &[pointer(1, 0, Move, 900), pointer(1, 0, Move, 0)]
    );
}

#[test]
fn an_interleaved_future_release_does_not_flush_current_ticks_held_move() {
    let mut session = session(None);
    session.input(pointer(0, 0, Down, 0)).unwrap();
    session.advance(1).unwrap();
    session.input(pointer(1, 0, Move, 100)).unwrap();
    session.input(pointer(2, 0, Up, 0)).unwrap();
    session.input(pointer(1, 0, Move, 200)).unwrap();
    let save = session.save().unwrap();
    let mut sim = Sim::load::<Trails>(&save).unwrap();
    assert_eq!(sim.held_moves().as_slice(), &[pointer(1, 0, Move, 200)]);
    session.advance(1).unwrap();

    let mut straight = session_of::<Trails>(None);
    straight.input(pointer(0, 0, Down, 0)).unwrap();
    straight.advance(1).unwrap();
    straight.input(pointer(1, 0, Move, 200)).unwrap();
    straight.input(pointer(2, 0, Up, 0)).unwrap();
    straight.advance(1).unwrap();
    assert_eq!(session.hash().unwrap(), straight.hash().unwrap());
}

struct MovesOnly;
impl Game for MovesOnly {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new().list(list()).pause("paused")
    }
    fn setup(w: &mut World, _: &Args) {
        w.insert_resource(Trail(0));
    }
    fn tick(w: &mut World, input: &Input, _: &Args) {
        let mut seen = w.resource::<Trail>().0;
        let mix = |s: u64, v: u64| s.rotate_left(7) ^ v.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for p in input.player(Player(0)).pointers() {
            if p.phase == PointerPhase::Move {
                let v = (p.position[0] as u64) ^ u64::from(p.view) << 32;
                seen = mix(seen, v.wrapping_add(1));
            }
        }
        w.resource_mut::<Trail>().0 = seen;
    }
    fn present(_: &Read, _: &mut exact_game_core::Present, _: &exact_game_core::Settings) {}
}

fn session_of<G: Game<Args = Args>>(seed: Option<Seed>) -> Session {
    let mut session = Session::new(1, 0);
    session.seed = seed;
    let args = data::encode(&Args::default());
    let origin = || Ok(Origin::of::<G>(Identity::default(), args, 5, |_| {}));
    session.make(origin).unwrap();
    session
}

#[test]
fn different_press_anchors_hash_differently_even_when_the_game_ignores_down_position() {
    let mut a = session_of::<MovesOnly>(None);
    let mut b = session_of::<MovesOnly>(None);
    a.input(pointer(0, 0, Down, 0)).unwrap();
    b.input(pointer(0, 0, Down, 1000)).unwrap();
    a.advance(1).unwrap();
    b.advance(1).unwrap();
    assert_ne!(a.hash().unwrap(), b.hash().unwrap());
    for s in [&mut a, &mut b] {
        s.input(pointer(1, 0, Move, 900)).unwrap();
        s.input(pointer(1, 0, Move, 100)).unwrap();
    }
    let sim_a = Sim::load::<MovesOnly>(&a.save().unwrap()).unwrap();
    let sim_b = Sim::load::<MovesOnly>(&b.save().unwrap()).unwrap();
    let (mut sim_a, mut sim_b) = (sim_a, sim_b);
    assert_eq!(
        sim_a.held_moves().as_slice(),
        &[pointer(1, 0, Move, 900), pointer(1, 0, Move, 100)]
    );
    assert_eq!(sim_b.held_moves().as_slice(), &[pointer(1, 0, Move, 100)]);
}

#[test]
fn a_checkpoint_rewind_restores_the_press_anchor_for_subsequent_moves() {
    let mut session = session(None);
    session.input(pointer(0, 0, Down, 1000)).unwrap();
    session.advance(1).unwrap();
    session.hold().unwrap();
    session.input(pointer(1, 0, Up, 1000)).unwrap();
    session.advance(1).unwrap();
    session.rewind().unwrap();
    // With anchor 1000 restored, 100 is farther (900) than 900 (100), so both are kept;
    // losing the anchor (or defaulting to 0) would keep only 900.
    session.input(pointer(1, 0, Move, 100)).unwrap();
    session.input(pointer(1, 0, Move, 900)).unwrap();
    let mut sim = Sim::load::<Trails>(&session.save().unwrap()).unwrap();
    assert_eq!(
        sim.held_moves().as_slice(),
        &[pointer(1, 0, Move, 100), pointer(1, 0, Move, 900)]
    );
}
