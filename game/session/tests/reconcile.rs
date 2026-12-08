//! After a world is restored (a rewind, a load and its resume) the session
//! reconciles it with the hub: what the restored world holds and the hub does not
//! is released, cancelled or set to the hub's value once, before the next tick,
//! with no later device event; what the hub holds and the world does not is let go
//! of without a press. Each `seeded_` test is a mutation the check beside it must
//! refuse.
mod script;

use exact_game_core::{
    data, Identity, InputEvent, InputKind, Player, Pointer, PointerPhase, Tick, ViewId,
};
use exact_game_drift::{Args, Drift, SEED};
use exact_game_input::AxisConfig;
use exact_game_session::{At, Bindings, DeviceEvent as D, GamepadAxis, GamepadButton, Origin, Pad};
use exact_game_session::{Seed, Session};
use script::{POINTS, SCALE, VIEW};

type Check = Result<(), String>;

fn session(seed: Option<Seed>, bindings: Bindings) -> Result<Session, String> {
    let mut session = bare(seed)?;
    session.devices(bindings)?;
    Ok(session)
}

/// A session with its world and view, and no device rules installed.
fn bare(seed: Option<Seed>) -> Result<Session, String> {
    let mut session = Session::new(1, 0);
    session.seed = seed;
    let args = data::encode(&Args::default());
    session.make(|| Ok(Origin::of::<Drift>(Identity::default(), args, SEED, |_| {})))?;
    session.attach(VIEW, POINTS, SCALE)?;
    Ok(session)
}

/// The script's bindings with D moving left, not right, and the stick unbound.
fn rebound() -> Bindings {
    let mut bindings = Bindings::new();
    for (action, key) in [("right", "ArrowRight"), ("left", "KeyD"), ("gust", "Space")] {
        bindings.bind_action(Player(0), action, key).unwrap();
    }
    bindings
}

fn key(session: &mut Session, code: &str, down: bool) -> Check {
    Ok(session.device(D::Key(code.into(), down))?)
}

/// What the world holds, each player's with its kind, once its queue is admitted.
fn world(session: &mut Session) -> Result<Vec<(Player, InputKind)>, String> {
    let holding = session.read(|sim| sim.holding())?;
    Ok(holding.into_iter().map(|e| (e.player, e.kind)).collect())
}

/// What `then` admits and the two ticks after it, with what the world then holds.
type Admitted = (Vec<InputEvent>, Vec<(Player, InputKind)>);
fn after(
    session: &mut Session,
    then: impl FnOnce(&mut Session) -> Check,
) -> Result<Admitted, String> {
    let _recording = session.read(|sim| sim.record_inputs())?;
    after_recorded(session, then)
}

fn after_recorded(
    session: &mut Session,
    then: impl FnOnce(&mut Session) -> Check,
) -> Result<Admitted, String> {
    then(session)?;
    session.advance(2)?;
    let queued = session.read(|sim| sim.inputs_queued(0))?;
    let admitted = queued?.into_iter().map(|(_, event)| event).collect();
    Ok((admitted, world(session)?))
}

fn at(tick: u64, player: u8, kind: InputKind) -> InputEvent {
    let (at, player) = (Tick(tick), Player(player));
    InputEvent { at, player, kind }
}

fn released(name: &str) -> InputKind {
    InputKind::Released(name.into())
}

fn expect(what: &str, got: Admitted, want: Admitted) -> Check {
    match got == want {
        true => Ok(()),
        false => Err(format!(
            "{what}: admitted {:?} and the world holds {:?}; want {:?} and {:?}",
            got.0, got.1, want.0, want.1
        )),
    }
}

/// D held into a checkpoint at 1, rebound to `left` (which releases `right`) a
/// tick later or at the checkpoint's own tick, and the world rewound: `right` is
/// released at 1 once, with no device event after the rewind.
fn rewound(seed: Option<Seed>, later: bool) -> Check {
    let mut session = session(seed, script::bindings())?;
    key(&mut session, "KeyD", true)?;
    session.advance(1)?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    session.hold()?;
    session.advance(u64::from(later))?;
    session.rebind(rebound())?;
    session.advance(1)?;
    let got = after_recorded(&mut session, |s| Ok(s.rewind()?))?;
    expect(
        "after a rewind across a rebinding",
        got,
        (vec![at(1, 0, released("right"))], vec![]),
    )
}

#[test]
fn a_rewind_across_a_rebinding_releases_with_no_device_event() {
    rewound(None, true).unwrap();
    rewound(None, false).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_restore_that_calls_nobody_is_refused() {
    let error = rewound(Some(Seed::RestoreCallsNobody), true).expect_err("not refused");
    assert!(
        error.contains("after a rewind across a rebinding"),
        "{error}"
    );
}

/// The same, then the rewound world reconciled again by resuming what the rules
/// hold: the second reconciliation admits nothing.
#[test]
fn a_world_reconciled_twice_admits_nothing_the_second_time() {
    let mut session = session(None, script::bindings()).unwrap();
    key(&mut session, "KeyD", true).unwrap();
    session.advance(1).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    session.rebind(rebound()).unwrap();
    session.advance(1).unwrap();
    let got = after_recorded(&mut session, |s| {
        s.rewind()?;
        let held = s.held().to_vec();
        Ok(s.resume(held)?)
    });
    let want = (vec![at(1, 0, released("right"))], vec![]);
    expect("reconciled twice", got.unwrap(), want).unwrap();
}

/// Two rebindings after a checkpoint holding `right`, each with D pressed again,
/// and a rewind followed by a gain of focus: `right` is released once, and `left`,
/// which the checkpoint never held, is not released.
fn twice(seed: Option<Seed>, back: Bindings) -> Check {
    let mut session = session(seed, script::bindings())?;
    key(&mut session, "KeyD", true)?;
    session.advance(1)?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    session.hold()?;
    session.advance(1)?;
    session.rebind(rebound())?;
    key(&mut session, "KeyD", false)?;
    session.rebind(back)?;
    key(&mut session, "KeyD", true)?;
    session.rebind(rebound())?;
    session.rebind(script::bindings())?;
    session.advance(1)?;
    let got = after_recorded(&mut session, |s| {
        s.rewind()?;
        Ok(s.device(D::Focus(true))?)
    })?;
    expect(
        "after a rewind across two rebindings",
        got,
        (vec![at(1, 0, released("right"))], vec![]),
    )
}

#[test]
fn a_rewind_across_two_rebindings_releases_what_the_checkpoint_held_once() {
    twice(None, rebound()).unwrap();
    twice(None, script::bindings()).unwrap();
}

/// A rewind to one checkpoint twice releases `right` each time.
#[test]
fn a_rewind_to_one_checkpoint_twice_releases_each_time() {
    let mut session = session(None, script::bindings()).unwrap();
    key(&mut session, "KeyD", true).unwrap();
    session.advance(1).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    session.advance(1).unwrap();
    session.rebind(rebound()).unwrap();
    session.advance(1).unwrap();
    let focus = |s: &mut Session| {
        s.rewind()?;
        Ok(s.device(D::Focus(true))?)
    };
    let want = (vec![at(1, 0, released("right"))], vec![]);
    expect(
        "the first rewind",
        after_recorded(&mut session, focus).unwrap(),
        want.clone(),
    )
    .unwrap();
    expect(
        "the second rewind",
        after_recorded(&mut session, focus).unwrap(),
        want,
    )
    .unwrap();
}

/// A rebinding that releases `right`, then a load of a save that holds nothing,
/// a checkpoint and a rewind to it: nothing is released into the loaded world.
#[test]
fn a_load_then_a_rewind_releases_nothing_of_the_world_replaced() {
    let mut session = session(None, script::bindings()).unwrap();
    let save = session.save().unwrap();
    key(&mut session, "KeyD", true).unwrap();
    session.advance(1).unwrap();
    session.rebind(rebound()).unwrap();
    session.advance(1).unwrap();
    session.load(&save).unwrap();
    session.device(D::Focus(true)).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    session.advance(2).unwrap();
    session.device(D::Focus(true)).unwrap();
    let got = after_recorded(&mut session, |s| {
        s.rewind()?;
        Ok(s.device(D::Focus(true))?)
    });
    expect("after a load and a rewind", got.unwrap(), (vec![], vec![])).unwrap();
}

/// D pressed after a checkpoint that holds nothing, and a rewind: nothing is
/// pressed, and D's release releases nothing, since the world never saw it.
fn unseen(seed: Option<Seed>) -> Check {
    let mut session = session(seed, script::bindings())?;
    session.advance(1)?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    session.hold()?;
    key(&mut session, "KeyD", true)?;
    session.advance(2)?;
    let got = after_recorded(&mut session, |s| {
        s.rewind()?;
        if seed == Some(Seed::ReconcilePresses) {
            key(s, "KeyD", true)?;
        }
        s.advance(1)?;
        key(s, "KeyD", false)
    })?;
    expect("after a rewind to before a press", got, (vec![], vec![]))
}

#[test]
fn a_rewind_to_before_a_press_presses_nothing_and_releases_nothing() {
    unseen(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reconciliation_that_presses_is_refused() {
    let error = unseen(Some(Seed::ReconcilePresses)).expect_err("not refused");
    assert!(
        error.contains("after a rewind to before a press"),
        "{error}"
    );
}

/// `steer` bound to a stick and to four keys; L holds it at 1 and the stick at
/// a third beyond its dead zone. A checkpoint, then the keys unbound: the hub
/// holds `steer` at the stick's value. The rewound world takes that value.
fn axis(seed: Option<Seed>) -> Check {
    let mut keys = script::bindings();
    let config = AxisConfig::new(0.0, 1.0).unwrap();
    let ijkl = ["KeyI", "KeyK", "KeyJ", "KeyL"];
    keys.bind_composite(Player(0), "steer", ijkl, config)
        .unwrap();
    let mut session = session(seed, keys)?;
    key(&mut session, "KeyL", true)?;
    session.device(D::Pad(0, Pad::Joined(Player(0))))?;
    session.device(D::Pad(0, Pad::Axis(GamepadAxis::LeftX, 0.5)))?;
    session.advance(1)?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    session.hold()?;
    session.rebind(script::bindings())?;
    session.advance(1)?;
    let stick = world(&mut session)?;
    let [(_, InputKind::Axis(_, [x, _]))] = &stick[..] else {
        return Err(format!("the stick alone holds {stick:?}"));
    };
    if *x == 0.0 || *x == 1.0 {
        return Err(format!("the stick alone holds {stick:?}"));
    }
    let got = after_recorded(&mut session, |s| Ok(s.rewind()?))?;
    let zero = InputKind::Axis("steer".into(), [0.; 2]);
    let want = (vec![at(1, 0, zero.clone())], vec![(Player(0), zero)]);
    expect("after a rewind across an axis rebound", got, want)
}

#[test]
fn a_rewind_zeros_the_axis() {
    axis(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reconciliation_that_skips_axes_is_refused() {
    let error = axis(Some(Seed::ReconcileSkipsAxes)).expect_err("not refused");
    assert!(
        error.contains("after a rewind across an axis rebound"),
        "{error}"
    );
}

/// A save during a drag, loaded under other bindings and resumed: the contact is
/// cancelled where it was last read, with no device event after.
fn contact(seed: Option<Seed>) -> Check {
    let mut first = session(seed, script::bindings())?;
    first.device(script::page([10.0, 20.0], PointerPhase::Down))?;
    first.device(script::page([30.0, 40.0], PointerPhase::Move))?;
    first.advance(1)?;
    let (save, data) = (first.save()?, first.held().to_vec());
    let mut second = session(seed, rebound())?;
    second.load(&save)?;
    let got = after(&mut second, |s| Ok(s.resume(data)?))?;
    let cancel = Pointer {
        position: [30 * 64, 40 * 64],
        view_size: [544 * 64; 2],
        view: VIEW.0,
        phase: PointerPhase::Cancel,
        ray: None,
    };
    let want = vec![at(1, 0, InputKind::Pointer(cancel))];
    expect("a drag loaded under other bindings", got, (want, vec![]))
}

#[test]
fn a_drag_loaded_under_other_bindings_is_cancelled() {
    contact(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reconciliation_that_skips_contacts_is_refused() {
    let error = contact(Some(Seed::ReconcileSkipsContacts)).expect_err("not refused");
    assert!(
        error.contains("a drag loaded under other bindings"),
        "{error}"
    );
}

/// Player one's gust on a pad's south button, player zero's `right` on D; player
/// one's gust rebound to the east button after a checkpoint, and a rewind: player
/// one's gust is released, and player zero's `right` stays held.
#[test]
fn a_rewind_releases_both_players() {
    let mut bindings = exact_game_drift::bindings();
    bindings
        .bind_action(Player(1), "gust", "GamepadSouth")
        .unwrap();
    let mut session = session(None, bindings.clone()).unwrap();
    key(&mut session, "KeyD", true).unwrap();
    session.device(D::Pad(0, Pad::Joined(Player(1)))).unwrap();
    session
        .device(D::Pad(0, Pad::Button(GamepadButton::South, true)))
        .unwrap();
    session.advance(1).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    let mut other = exact_game_drift::bindings();
    other.bind_action(Player(1), "gust", "GamepadEast").unwrap();
    session.rebind(other).unwrap();
    session.advance(1).unwrap();
    let got = after_recorded(&mut session, |s| Ok(s.rewind()?)).unwrap();
    let want = (
        vec![at(1, 0, released("right")), at(1, 1, released("gust"))],
        vec![],
    );
    expect("after a rewind across one player's rebinding", got, want).unwrap();
}

/// D held and saved, then loaded and resumed under the same bindings with no
/// device event: nothing is admitted and `right` stays held.
#[test]
fn a_resume_under_the_same_bindings_admits_nothing() {
    let mut first = session(None, script::bindings()).unwrap();
    key(&mut first, "KeyD", true).unwrap();
    first.advance(1).unwrap();
    let (save, data) = (first.save().unwrap(), first.held().to_vec());
    let mut second = session(None, script::bindings()).unwrap();
    second.load(&save).unwrap();
    let got = after(&mut second, |s| Ok(s.resume(data)?)).unwrap();
    let right = (Player(0), InputKind::Pressed("right".into()));
    expect(
        "resumed under the same bindings",
        got,
        (vec![], vec![right]),
    )
    .unwrap();
}

/// D held and saved; in another session the rules installed before or after the
/// load (`first`), resumed from the save's data or not, and ticks run by `advance`
/// or by `live`. Resumed, nothing is admitted and `right` stays held; not resumed,
/// `right` is released at 1, with no device event.
fn installed(seed: Option<Seed>, first: bool, resumed: bool, live: bool) -> Check {
    let mut saved = session(None, script::bindings())?;
    key(&mut saved, "KeyD", true)?;
    saved.advance(1)?;
    let (save, data) = (saved.save()?, saved.held().to_vec());
    let mut session = bare(seed)?;
    if first {
        session.devices(script::bindings())?;
    }
    session.load(&save)?;
    if !first {
        session.devices(script::bindings())?;
    }
    let _recording = session.read(|sim| sim.record_inputs())?;
    if resumed {
        session.resume(data)?;
    }
    // The fixture sets no camera until a body has a transform, and `live` asks
    // each view whether it wants a frame: a live run keeps no view.
    if live {
        session.detach(VIEW)?;
    }
    match live {
        true => drop([session.live(0)?, session.live(50_000_000)?]),
        false => session.advance(2)?,
    }
    let queued = session.read(|sim| sim.inputs_queued(0))?;
    let got = (
        queued?.into_iter().map(|(_, e)| e).collect(),
        world(&mut session)?,
    );
    let right = (Player(0), InputKind::Pressed("right".into()));
    let want = match resumed {
        true => (vec![], vec![right]),
        false => (vec![at(1, 0, released("right"))], vec![]),
    };
    let what = format!("rules installed first {first}, resumed {resumed}, live {live}");
    expect(&what, got, want)
}

#[test]
fn rules_installed_before_or_after_a_load_reconcile_it() {
    let cases = (0..8).map(|i| [0, 1, 2].map(|b| i >> b & 1 == 1));
    let failed: Vec<_> = cases
        .filter_map(|[f, r, l]| installed(None, f, r, l).err())
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_rules_installed_as_settled_are_refused() {
    let error = installed(Some(Seed::InstalledSettled), false, false, false);
    let error = error.expect_err("not refused");
    assert!(error.contains("rules installed first false"), "{error}");
}

/// Rules installed on a fresh world that holds nothing admit nothing.
#[test]
fn rules_installed_on_a_fresh_world_admit_nothing() {
    let mut session = bare(None).unwrap();
    session.devices(script::bindings()).unwrap();
    let got = after(&mut session, |_| Ok(())).unwrap();
    expect("a fresh world", got, (vec![], vec![])).unwrap();
}

/// A pointer at `points` in view `view`, at one pixel a point from the origin.
fn pointer(view: u32, points: [f64; 2], phase: PointerPhase) -> D {
    let (view, origin, ratio) = (ViewId(view), [0.0; 2], 1.0);
    D::Pointer(At {
        view,
        at: points,
        origin,
        ratio,
        phase,
    })
}

/// Views A (the script's) and B. Pressed in A, a checkpoint during the drag, the
/// press let go in A at (30, 40), the cursor moved over B, and a rewind: the
/// restored contact is cancelled where it was last read in A, at A's size.
fn views(seed: Option<Seed>) -> Check {
    let mut session = session(seed, script::bindings())?;
    session.attach(ViewId(1), [300.0, 200.0], SCALE)?;
    session.device(pointer(0, [10.0, 20.0], PointerPhase::Down))?;
    session.advance(1)?;
    let _recording = session.read(|sim| sim.record_inputs())?;
    session.hold()?;
    session.device(pointer(0, [30.0, 40.0], PointerPhase::Up))?;
    session.device(pointer(1, [5.0, 6.0], PointerPhase::Move))?;
    session.advance(1)?;
    let got = after_recorded(&mut session, |s| Ok(s.rewind()?))?;
    let cancel = Pointer {
        position: [30 * 64, 40 * 64],
        view_size: [544 * 64; 2],
        view: VIEW.0,
        phase: PointerPhase::Cancel,
        ray: None,
    };
    let want = vec![at(1, 0, InputKind::Pointer(cancel))];
    expect(
        "a contact in A rewound after a move over B",
        got,
        (want, vec![]),
    )
}

#[test]
fn a_contact_is_cancelled_where_its_own_view_last_read_it() {
    views(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_one_pointer_for_all_views_is_refused() {
    let error = views(Some(Seed::OnePointer)).expect_err("not refused");
    assert!(error.contains("rewound after a move over B"), "{error}");
}

/// The cursor read in one world, and a save holding a drag loaded with no resume
/// data: the cursor belongs to the world replaced, so the contact, never read in
/// this world, is cancelled where the world holds it: at no position, no size.
#[test]
fn a_load_forgets_where_the_cursor_was_read() {
    let mut first = session(None, script::bindings()).unwrap();
    first
        .device(script::page([10.0, 20.0], PointerPhase::Down))
        .unwrap();
    first.advance(1).unwrap();
    let save = first.save().unwrap();
    let mut second = session(None, script::bindings()).unwrap();
    let moved = script::page([50.0, 60.0], PointerPhase::Move);
    second.device(moved).unwrap();
    second.advance(1).unwrap();
    second.load(&save).unwrap();
    let got = after(&mut second, |_| Ok(())).unwrap();
    let cancel = Pointer {
        position: [0; 2],
        view_size: [0; 2],
        view: VIEW.0,
        phase: PointerPhase::Cancel,
        ray: None,
    };
    let want = vec![at(1, 0, InputKind::Pointer(cancel))];
    expect("a drag loaded after a cursor read", got, (want, vec![])).unwrap();
}

fn live_resume(seed: Option<Seed>, devices: bool) -> Check {
    let mut saved = session(None, script::bindings())?;
    key(&mut saved, "KeyD", true)?;
    saved.device(script::page([10.0, 20.0], PointerPhase::Down))?;
    saved.advance(1)?;
    let (save, saved_hash) = (saved.save()?, saved.hash()?);

    let mut native = session(None, script::bindings())?;
    native.load(&save)?;
    let _native_rec = native.read(|sim| sim.record_inputs())?;
    key(&mut native, "KeyD", false)?;
    native.device(script::page([10.0, 20.0], PointerPhase::Cancel))?;
    key(&mut native, "Space", true)?;
    native.device(script::page([30.0, 40.0], PointerPhase::Down))?;
    let native_presses: Vec<_> = native
        .read(|sim| sim.inputs_queued(0))??
        .into_iter()
        .skip(2)
        .map(|(_, e)| (e.player, e.kind))
        .collect();
    native.advance(1)?;
    let (released_hash, released_held) = (native.hash()?, world(&mut native)?);

    let mut restored = if devices {
        session(seed, script::bindings())?
    } else {
        bare(seed)?
    };
    restored.load(&save)?;
    let _recording = restored.read(|sim| sim.record_inputs())?;
    restored.resume_live()?;
    if restored.hash()? != saved_hash {
        return Err("a live resume changed the loaded hash before its next tick".into());
    }
    if devices {
        key(&mut restored, "Space", true)?;
        restored.device(script::page([30.0, 40.0], PointerPhase::Down))?;
    } else {
        for (player, kind) in &native_presses {
            restored.input(InputEvent {
                at: restored.next_tick().unwrap(),
                player: *player,
                kind: kind.clone(),
            })?;
        }
    }
    let queued = restored.read(|sim| sim.inputs_queued(0))??;
    let releases_first = queued.first().is_some_and(|(_, event)| {
        matches!(&event.kind, InputKind::Released(name) if name == "right")
    }) && queued.get(1).is_some_and(|(_, event)| {
        matches!(&event.kind, InputKind::Pointer(pointer) if pointer.phase == PointerPhase::Cancel)
    });
    if queued.len() != 4 || !releases_first {
        return Err(format!(
            "a live resume did not queue its releases before {} later inputs",
            queued.len().saturating_sub(2)
        ));
    }
    restored.advance(1)?;
    let held = world(&mut restored)?;
    if restored.hash()? != released_hash || held != released_held {
        return Err(format!(
            "a live resume ended at {:016x} holding {held:?}, not the ordered native release and press {:016x} holding {released_held:?}",
            restored.hash()?,
            released_hash
        ));
    }
    Ok(())
}

#[test]
fn a_live_resume_releases_saved_controls_before_a_new_key_and_contact() {
    live_resume(None, true).unwrap();
    live_resume(None, false).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_live_resume_that_reconciles_nothing_is_refused() {
    let error = live_resume(Some(Seed::LiveResumeDoesNothing), false).expect_err("not refused");
    assert!(error.contains("releases before"), "{error}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_live_resume_that_takes_releases_at_the_tick_is_refused() {
    let error = live_resume(Some(Seed::LiveResumeAtTick), false).expect_err("not refused");
    assert!(error.contains("releases before"), "{error}");
}

#[test]
fn a_rewind_to_before_a_contact_drops_the_phantom_contact_silently() {
    use exact_game_session::Held;
    let mut session = session(None, script::bindings()).unwrap();
    session.advance(1).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    session
        .device(pointer(0, [10.0, 20.0], PointerPhase::Down))
        .unwrap();
    session.advance(1).unwrap();
    let got = after_recorded(&mut session, |s| {
        s.rewind()?;
        assert!(
            !s.held().iter().any(|h| matches!(h, Held::Contact(_))),
            "rewind left phantom contact held: {:?}",
            s.held()
        );
        s.advance(1)?;
        let before_hash = s.hash()?;
        s.device(pointer(0, [15.0, 25.0], PointerPhase::Move))?;
        assert!(!s.nudged(), "stray pointer move woke session");
        assert_eq!(s.hash()?, before_hash);
        s.device(pointer(0, [15.0, 25.0], PointerPhase::Up))?;
        assert!(!s.nudged(), "stray pointer up woke session");
        s.device(D::Focus(false))?;
        assert!(!s.nudged(), "focus loss with phantom contact woke session");
        Ok(())
    })
    .unwrap();
    expect("after rewind before contact", got, (vec![], vec![])).unwrap();
}

#[test]
fn a_rewind_cancels_the_active_contact_in_its_own_view() {
    use exact_game_session::Held;
    let mut session = session(None, script::bindings()).unwrap();
    session.attach(ViewId(1), [300.0, 200.0], SCALE).unwrap();
    session
        .device(pointer(0, [10.0, 20.0], PointerPhase::Down))
        .unwrap();
    session.advance(1).unwrap();
    let _recording = session.read(|sim| sim.record_inputs()).unwrap();
    session.hold().unwrap();
    session
        .device(pointer(1, [5.0, 6.0], PointerPhase::Move))
        .unwrap();
    assert!(
        session
            .held()
            .iter()
            .any(|h| matches!(h, Held::Contact(p) if p.view == 0)),
        "move in view 1 overwrote view 0 contact: {:?}",
        session.held()
    );
    session
        .device(pointer(1, [5.0, 6.0], PointerPhase::Up))
        .unwrap();
    assert!(
        session
            .held()
            .iter()
            .any(|h| matches!(h, Held::Contact(p) if p.view == 0)),
        "up in view 1 dropped view 0 contact: {:?}",
        session.held()
    );
    let got = after_recorded(&mut session, |s| Ok(s.rewind()?)).unwrap();
    let cancel = Pointer {
        position: [640, 1280],
        view_size: [34816; 2],
        view: 0,
        phase: PointerPhase::Cancel,
        ray: None,
    };
    expect(
        "rewind after move and up on another view",
        got,
        (vec![at(1, 0, InputKind::Pointer(cancel))], vec![]),
    )
    .unwrap();
    assert!(!session.held().iter().any(|h| matches!(h, Held::Contact(_))));
}
