//! The page's half of the device rules, as the shell's calls the worker makes
//! (`exact_game_web::devices`), run here on the page's own session: a key goes
//! through the game's bindings to the world as a window's does, a rebinding from
//! the page moves an action to another key, and a row the shell cannot read is
//! refused before anything changes. Each `seeded_` test is a mutation the check
//! beside it refuses.
// An Android build links neither the page's crates nor the scenario drive.
#![cfg(not(target_os = "android"))]

mod support;

use exact_game_core::data;
use exact_game_greybox::*;
use exact_game_web::devices;

/// The page's session: the field made from its arguments and seed, its view
/// attached and its bindings installed, as the worker makes it.
fn page() -> exact_game_web::Session {
    let mut s = exact_game_web::Session::new(1, 0);
    let mut bytes = data::encode(&Args::default());
    bytes.extend(SEED.to_le_bytes());
    s.bytes = bytes;
    assert_eq!(s.make::<Greybox>(), 0, "{}", s.message);
    let [width, height] = support::POINTS;
    assert_eq!(s.attach(0, width, height, 1.0), 0, "{}", s.message);
    assert_eq!(devices::install(&mut s, bindings()), 0, "{}", s.message);
    s
}

/// A key, by its code, as the worker hands it over.
fn key(s: &mut exact_game_web::Session, code: &str, down: bool) -> u32 {
    s.bytes = code.as_bytes().to_vec();
    devices::key(s, down)
}

fn run(s: &mut exact_game_web::Session, ticks: u64) {
    assert_eq!(s.advance(ticks), 0, "{}", s.message);
}

fn lit(s: &mut exact_game_web::Session) -> Option<u64> {
    s.shared().read(support::lit).unwrap()
}

/// The walk: W for 90 ticks, then `press` for one; the beacon's lit tick.
fn walk(s: &mut exact_game_web::Session, press: &str) -> Option<u64> {
    assert_eq!(key(s, "KeyW", true), 0);
    run(s, 90);
    assert_eq!(key(s, "KeyW", false), 0);
    assert_eq!(key(s, press, true), 0);
    run(s, 1);
    assert_eq!(key(s, press, false), 0);
    run(s, 1);
    lit(s)
}

#[test]
fn the_pages_keys_reach_the_world_as_the_windows_do() {
    let mut page = page();
    assert_eq!(walk(&mut page, "KeyE"), Some(90));
    let mut window = support::session(Args::default());
    support::key(&mut window, "KeyW", true);
    support::run(&mut window, 90);
    support::key(&mut window, "KeyW", false);
    support::key(&mut window, "KeyE", true);
    support::run(&mut window, 1);
    support::key(&mut window, "KeyE", false);
    support::run(&mut window, 1);
    let page_hash = page.shared().hash().unwrap();
    assert_eq!(page_hash, window.hash().unwrap());
}

#[test]
fn standard_pad_up_and_east_reach_the_beacon_like_w_and_e() {
    let mut keyboard = page();
    assert_eq!(walk(&mut keyboard, "KeyE"), Some(90));
    let mut pad = page();
    assert_eq!(devices::pad_join(&mut pad, 3), 0);
    assert_eq!(devices::pad_axis(&mut pad, 3, 1, -1.0), 0);
    run(&mut pad, 90);
    assert_eq!(devices::pad_axis(&mut pad, 3, 1, 0.0), 0);
    assert_eq!(devices::pad_button(&mut pad, 3, 1, true), 0);
    run(&mut pad, 1);
    assert_eq!(devices::pad_leave(&mut pad, 3), 0);
    run(&mut pad, 1);
    assert_eq!(lit(&mut pad), Some(90));
    assert_eq!(
        pad.shared().hash().unwrap(),
        keyboard.shared().hash().unwrap()
    );
}

fn resume(game: &mut exact_game_web::Session, using_key: bool) -> u32 {
    let keys = if using_key {
        vec![String::from("KeyE")]
    } else {
        vec![]
    };
    let mask = if using_key { 0 } else { 1 << 1 };
    game.bytes = data::encode(&devices::Physical {
        keys,
        pads: vec![[3, mask]],
        ..Default::default()
    });
    devices::pad_resume(game)
}

#[test]
fn a_live_east_button_or_e_absent_from_the_save_still_lights_the_beacon() {
    let mut game = page();
    assert_eq!(key(&mut game, "KeyW", true), 0);
    run(&mut game, 90);
    assert_eq!(key(&mut game, "KeyW", false), 0);
    assert_eq!(game.save(), 0);
    let save = game.output.clone();
    for using_key in [false, true] {
        game.bytes = save.clone();
        assert_eq!(game.load(), 0);
        assert_eq!(resume(&mut game, using_key), 0, "{}", game.message);
        run(&mut game, 1);
        assert_eq!(lit(&mut game), Some(90));
    }
}

#[test]
fn a_held_east_button_or_a_switch_to_e_does_not_light_the_beacon_again_on_load() {
    let mut game = page();
    assert_eq!(devices::pad_join(&mut game, 3), 0);
    assert_eq!(devices::pad_button(&mut game, 3, 1, true), 0);
    assert_eq!(devices::pad_axis(&mut game, 3, 1, -1.0), 0);
    run(&mut game, 90);
    assert_eq!(devices::pad_axis(&mut game, 3, 1, 0.0), 0);
    assert_eq!(game.save(), 0);
    let save = game.output.clone();
    run(&mut game, 1);
    assert_eq!(lit(&mut game), None);
    let uninterrupted = game.shared().hash().unwrap();
    for using_key in [false, true] {
        game.bytes = save.clone();
        assert_eq!(game.load(), 0);
        assert_eq!(resume(&mut game, using_key), 0, "{}", game.message);
        run(&mut game, 1);
        assert_eq!(lit(&mut game), None);
        assert_eq!(game.shared().hash().unwrap(), uninterrupted);
        if using_key {
            assert_eq!(key(&mut game, "KeyE", false), 0);
        } else {
            assert_eq!(devices::pad_button(&mut game, 3, 1, false), 0);
        }
        assert_eq!(devices::pad_button(&mut game, 3, 1, true), 0);
        run(&mut game, 1);
        assert_eq!(lit(&mut game), Some(91));
    }
}

#[test]
fn a_refused_east_press_on_load_still_releases_every_saved_action() {
    let mut game = settled();
    for i in 0..exact_game_core::PlayerInput::MAX_ACTIONS {
        control(&mut game, &format!("z{i}"), true);
    }
    run(&mut game, 1);
    assert_eq!(game.save(), 0);
    game.bytes = game.output.clone();
    assert_eq!(game.load(), 0);
    assert_eq!(resume(&mut game, false), 1);
    assert!(game.message.contains("act"), "{}", game.message);
    run(&mut game, 1);
    assert!(game.shared().read(|sim| sim.holding().is_empty()).unwrap());
    assert_eq!(game.shared().held().len(), 2, "bindings and pad only");
}

#[test]
fn loading_between_a_pad_change_and_its_frame_keeps_the_physical_pad_usable() {
    let mut game = page();
    assert_eq!(game.save(), 0);
    let initial = game.output.clone();
    game.stamp(1.0);
    assert_eq!(devices::pad_join(&mut game, 7), 0);
    game.bytes = initial.clone();
    assert_eq!(game.load(), 0);
    // The worker reapplies the held stick before the first loaded tick.
    assert_eq!(
        devices::pad_axis(&mut game, 7, 1, -1.0),
        0,
        "{}",
        game.message
    );
    run(&mut game, 90);
    assert_eq!(devices::pad_button(&mut game, 7, 1, true), 0);
    run(&mut game, 1);
    assert_eq!(lit(&mut game), Some(90));
    game.stamp(2.0);
    assert_eq!(devices::pad_leave(&mut game, 7), 0);
    game.bytes = initial;
    assert_eq!(game.load(), 0);
    assert_eq!(devices::pad_join(&mut game, 7), 0, "{}", game.message);
    assert_eq!(devices::pad_leave(&mut game, 7), 0);
    assert_eq!(game.shared().held().len(), 1, "only the bindings");
}

#[test]
fn a_refused_load_does_not_swallow_a_pending_pad_release() {
    let mut game = page();
    assert_eq!(devices::pad_join(&mut game, 7), 0);
    assert_eq!(devices::pad_button(&mut game, 7, 0, true), 0);
    run(&mut game, 1);
    game.stamp(1.0);
    assert_eq!(devices::pad_leave(&mut game, 7), 0);
    game.bytes.clear();
    assert_ne!(game.load(), 0);
    run(&mut game, 1);
    assert_eq!(game.shared().held().len(), 1, "only the bindings");
}

#[test]
fn invalid_standard_controls_cannot_alias_a_button_or_trigger() {
    let mut game = page();
    assert_eq!(devices::pad_join(&mut game, 0), 0);
    for code in [
        devices::pad_button(&mut game, 0, 17, true),
        devices::pad_axis(&mut game, 0, 6, 1.0),
        devices::pad_axis(&mut game, 0, 0, f32::NAN),
    ] {
        assert_ne!(code, 0);
    }
    assert_eq!(
        game.shared().held().len(),
        2,
        "only the bindings and connection"
    );
}

/// Rows that bind act to F alone, and the walk and jump as they were.
const REBOUND: &str =
    "act KeyF\njump Space\nmove KeyW KeyS KeyA KeyD\nmove ArrowUp ArrowDown ArrowLeft ArrowRight\nlook KeyI KeyK KeyJ KeyL\nlook PointerMotion";

fn rebound(rows: &str) -> (Option<u64>, Option<u64>) {
    let mut s = page();
    s.bytes = rows.as_bytes().to_vec();
    assert_eq!(devices::rebind(&mut s), 0, "{}", s.message);
    let by_e = walk(&mut s, "KeyE");
    assert_eq!(key(&mut s, "KeyF", true), 0);
    run(&mut s, 1);
    (by_e, lit(&mut s))
}

#[test]
fn a_rebinding_from_the_page_moves_act_to_another_key() {
    assert_eq!(rebound(REBOUND), (None, Some(92)));
}

/// Rows refused, each with its code and the words of its fix, and the bindings as
/// they were: E still lights the beacon.
fn refused(rows: &str, code: &str, fix: &str) {
    let mut s = page();
    s.bytes = rows.as_bytes().to_vec();
    assert_eq!(devices::rebind(&mut s), 1, "{rows:?} was taken");
    assert_eq!(
        (s.code, s.message.contains(fix)),
        (code, true),
        "{rows:?}: {}",
        s.message
    );
    assert_eq!(
        walk(&mut s, "KeyE"),
        Some(90),
        "{rows:?} changed the bindings"
    );
}

/// A rebinding the bindings refuse is refused with the overlap and its fix: F on
/// both `act` and `jump`, and `move` both an action and an axis.
#[test]
fn a_rebinding_the_bindings_refuse_is_refused_and_e_still_lights() {
    let overlap = "remove one overlapping binding";
    let twice = format!("{REBOUND}\njump KeyF");
    refused(
        &twice,
        "E0183",
        &format!("`KeyF` (`act`) vs `KeyF` (`jump`); {overlap}"),
    );
    refused(
        &format!("{REBOUND}\nmove KeyG"),
        "E0183",
        "`KeyG` (`move`) vs",
    );
    refused(&format!("{REBOUND}\nmove KeyG"), "E0183", overlap);
}

/// A control the bindings do not know is refused with the input crate's own
/// refusal, which names the nearest controls; a row of neither shape, with the two
/// shapes a row takes.
#[test]
fn a_row_it_cannot_read_is_refused_with_its_fix_and_changes_nothing() {
    let unknown = "unknown physical control `KeySpace`; use one of `Space`";
    refused("act KeySpace", "E0183", unknown);
    refused(
        "move KeyW KeyS KeyA KeySpace",
        "E0183",
        "unknown physical control `KeySpace`",
    );
    let shapes = "fix: write an action and its control (`act KeyF`), or an axis and its keys up, down, left and right (`move KeyW KeyS KeyA KeyD`)";
    for rows in [
        "act",
        "act KeyF KeyG",
        "move KeyW KeyS KeyA",
        "act KeyF\nact KeyF KeyG",
    ] {
        refused(rows, "E0193", shapes);
    }
    refused("act KeyF\nact KeyF KeyG", "E0193", "binding row 2 ");
}

/// A loss of focus releases what is held: W held across it walks no further.
#[test]
fn a_loss_of_focus_releases_the_walk() {
    let mut s = page();
    assert_eq!(key(&mut s, "KeyW", true), 0);
    run(&mut s, 30);
    assert_eq!(devices::focus(&mut s, false), 0);
    run(&mut s, 30);
    let stopped = s.shared().read(support::position).unwrap();
    run(&mut s, 30);
    assert_eq!(s.shared().read(support::position).unwrap(), stopped);
}

/// A control of the page's own (a button through `press` and `release`) holding
/// or letting go of an action, as the worker hands it over.
fn control(s: &mut exact_game_web::Session, action: &str, down: bool) {
    s.bytes = action.as_bytes().to_vec();
    assert_eq!(devices::action(s, down), 0, "{}", s.message);
}

/// The page's session after its first tick, which settles the rules installed
/// with the world, as a page has run before a player can press anything.
fn settled() -> exact_game_web::Session {
    let mut s = page();
    run(&mut s, 1);
    s
}

/// The actions the world holds after the next tick, and the presses and releases
/// it was given since `recording` began.
fn after_a_tick(s: &mut exact_game_web::Session) -> (Vec<String>, Vec<String>) {
    run(s, 1);
    let holding = s.shared().read(|sim| sim.holding()).unwrap();
    let held = holding.into_iter().filter_map(|e| match e.kind {
        exact_game_core::InputKind::Pressed(name) => Some(name),
        _ => None,
    });
    let queued = s
        .shared()
        .read(|sim| sim.inputs_queued(0))
        .unwrap()
        .unwrap();
    let given = queued.into_iter().filter_map(|(_, e)| match e.kind {
        exact_game_core::InputKind::Pressed(name) => Some(format!("+{name}")),
        exact_game_core::InputKind::Released(name) => Some(format!("-{name}")),
        _ => None,
    });
    (held.collect(), given.collect())
}

/// What the world holds and was given after each tick of two orders: the
/// control, then E pressed and let go under it, then the control let go; E, then
/// the control pressed and let go under it, then E let go.
fn under_one_arbiter(seed: Option<exact_game_session::Seed>) -> Vec<(Vec<String>, Vec<String>)> {
    let mut readings = Vec::new();
    for control_first in [true, false] {
        let mut s = settled();
        s.shared().seed = seed;
        let _recording = s.shared().read(|sim| sim.record_inputs()).unwrap();
        let (outer, inner) = match control_first {
            true => (None, Some("KeyE")),
            false => (Some("KeyE"), None),
        };
        let hold = |s: &mut exact_game_web::Session, key_: Option<&str>, down| match key_ {
            Some(code) => assert_eq!(key(s, code, down), 0),
            None => control(s, "act", down),
        };
        hold(&mut s, outer, true);
        hold(&mut s, inner, true);
        hold(&mut s, inner, false);
        readings.push(after_a_tick(&mut s));
        hold(&mut s, outer, false);
        readings.push(after_a_tick(&mut s));
    }
    readings
}

/// The world holds an action while the page's control or a key bound to it holds
/// it, and is given one press and one release for it: E pressed and let go under
/// the control releases nothing, and the control let go under E neither.
#[test]
fn one_arbiter_holds_an_action_for_the_pages_control_and_its_keys() {
    let reading = |held: &[&str], given: &[&str]| {
        let all = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        (all(held), all(given))
    };
    let (held, released) = (
        reading(&["act"], &["+act"]),
        reading(&[], &["+act", "-act"]),
    );
    let want = vec![held.clone(), released.clone(), held, released];
    assert_eq!(under_one_arbiter(None), want);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_action_its_keys_press_and_release_under_the_control_is_refused() {
    let seeded = under_one_arbiter(Some(exact_game_session::Seed::ActionOwnedTwice));
    assert_eq!(
        seeded[0].0,
        Vec::<String>::new(),
        "E let go under the control"
    );
}

/// A loss of focus releases what the page's controls hold as it releases keys,
/// once, and a control pressed after it holds its action again.
#[test]
fn a_loss_of_focus_releases_the_pages_controls_too() {
    for with_e in [false, true] {
        let mut s = settled();
        let _recording = s.shared().read(|sim| sim.record_inputs()).unwrap();
        control(&mut s, "act", true);
        if with_e {
            assert_eq!(key(&mut s, "KeyE", true), 0);
        }
        assert_eq!(devices::focus(&mut s, false), 0);
        let (held, given) = after_a_tick(&mut s);
        assert_eq!(
            (held, given),
            (vec![], vec!["+act".to_string(), "-act".to_string()]),
            "after the loss of focus, E held: {with_e}"
        );
        control(&mut s, "act", true);
        let held = after_a_tick(&mut s).0;
        assert_eq!(held, vec!["act".to_string()], "the control pressed again");
    }
}

#[test]
fn the_page_delivers_the_window_callback_table_to_the_tick() {
    let cases = include_str!("../../../session/tests/fixtures/pointer-travel.txt");
    for row in cases.lines().filter(|s| !s.starts_with('#')) {
        let mut values = row.split('|').map(|parts| {
            let mut words = parts.split_whitespace().map(|w| w.parse::<f64>().unwrap());
            [words.next().unwrap(), words.next().unwrap()]
        });
        let [x, y] = values.next().unwrap();
        let mut s = page();
        assert_eq!(devices::lock(&mut s, true), 0);
        for v in values {
            assert_eq!(devices::motion(&mut s, v), 0);
        }
        run(&mut s, 1);
        let axis = s
            .shared()
            .read(|sim| {
                sim.holding()
                    .into_iter()
                    .find_map(|e| match e.kind {
                        exact_game_core::InputKind::Axis(name, v) if name == "look" => Some(v),
                        _ => None,
                    })
                    .unwrap_or_default()
            })
            .unwrap();
        assert_eq!(
            axis,
            [x as f32, -(y as f32)].map(|v| v / 64.0 * 0.0025),
            "{row}"
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
#[test]
fn split_wheel_pixels_reach_both_hosts_across_ticks_load_and_rewind() {
    use exact_game_core::{InputKind, Player};
    use exact_game_native::{Event, World};
    use exact_game_session::{Session, ViewStorage};

    fn rewind(s: &mut Session<impl ViewStorage>) {
        s.hold().unwrap();
        s.device(exact_game_session::DeviceEvent::Wheel([0.0, 9.0]))
            .unwrap();
        s.rewind().unwrap();
    }

    fn direction(s: &mut Session<impl ViewStorage>) -> Vec<i32> {
        let _record = s.read(|sim| sim.record_inputs()).unwrap();
        s.advance(1).unwrap();
        s.read(|sim| {
            sim.inputs_queued(0)
                .unwrap()
                .into_iter()
                .filter_map(|(_, e)| match e.kind {
                    InputKind::Pressed(n) if n == "next" => Some(1),
                    InputKind::Pressed(n) if n == "previous" => Some(-1),
                    _ => None,
                })
                .collect()
        })
        .unwrap()
    }

    let cases = include_str!("../../../session/tests/fixtures/wheel-travel.txt");
    for row in cases.lines().filter(|s| !s.starts_with('#')) {
        let mut fields = row.split('|').map(str::trim);
        let expected: i32 = fields.next().unwrap().parse().unwrap();
        let parts: Vec<Vec<f64>> = fields
            .map(|s| s.split_whitespace().map(|p| p.parse().unwrap()).collect())
            .collect();
        for history in ["live", "load", "rewind"] {
            let mut p = page();
            let mut b = bindings();
            for (name, button) in [("next", "WheelDown"), ("previous", "WheelUp")] {
                b.bind_action(Player(0), name, button).unwrap();
            }
            assert_eq!(devices::install(&mut p, b.clone()), 0);
            let mut window = World::new(
                support::session(Args::default()),
                Some(b.clone()),
                Box::new(()),
            )
            .unwrap();
            window.apply(Event::Rebind(b)).unwrap();
            assert_eq!(devices::lock(&mut p, true), 0);
            window.apply(Event::PointerLock(true)).unwrap();
            for (i, pixels) in parts.iter().enumerate() {
                for px in pixels {
                    let lines = [0.0, px / 16.0];
                    assert_eq!(devices::wheel(&mut p, lines), 0);
                    window.apply(Event::Wheel(lines)).unwrap();
                }
                if i == 0 {
                    run(&mut p, 1);
                    window.session.advance(1).unwrap();
                    match history {
                        "load" => {
                            assert_eq!(p.save(), 0);
                            let bytes = p.output.clone();
                            p.bytes = bytes;
                            assert_eq!(p.load(), 0);
                            let world = window.session.save().unwrap();
                            window.session.load(&world).unwrap();
                        }
                        "rewind" => {
                            rewind(p.shared());
                            rewind(&mut window.session);
                        }
                        _ => {}
                    }
                    assert_eq!(devices::lock(&mut p, true), 0);
                    window.apply(Event::PointerLock(true)).unwrap();
                }
            }
            for actual in [direction(p.shared()), direction(&mut window.session)] {
                assert_eq!(
                    actual,
                    if expected == 0 || (history != "live" && parts[0].iter().any(|n| *n != 0.0)) {
                        vec![]
                    } else {
                        vec![expected]
                    },
                    "{history}: {row}"
                );
            }
        }
    }
}

#[test]
fn rebound_look_keeps_both_sensitivities() {
    let mut p = page();
    p.bytes = REBOUND.as_bytes().to_vec();
    assert_eq!(devices::rebind(&mut p), 0);
    assert_eq!(devices::lock(&mut p, true), 0);
    assert_eq!(key(&mut p, "KeyL", true), 0);
    assert_eq!(devices::motion(&mut p, [100.0, 0.0]), 0);
    run(&mut p, 1);
    assert!(p
        .shared()
        .read(|sim| sim.holding().iter().any(|e| matches!(&e.kind,
        exact_game_core::InputKind::Axis(n, v) if n == "look" && *v == [0.28125, 0.0])))
        .unwrap());
}

#[test]
fn a_released_w_stays_released_when_loading_its_save() {
    let mut p = page();
    assert_eq!(key(&mut p, "KeyW", true), 0);
    run(&mut p, 2);
    assert_eq!(p.save(), 0);
    let save = p.output.clone();
    assert_eq!(key(&mut p, "KeyW", false), 0);
    p.bytes = save;
    assert_eq!(p.load(), 0);
    run(&mut p, 4);
    assert!(!p.shared().sim().unwrap().holding().iter().any(
        |e| matches!(&e.kind,exact_game_core::InputKind::Axis(n,v) if n=="move" && *v!=[0.;2])
    ));
}

fn restored_contact(revive: bool) -> bool {
    let mut p = page();
    let point = |p: &mut exact_game_web::Session, phase| {
        assert_eq!(devices::pointer(p, [10., 20.], [0., 0.], phase), 0);
    };
    point(&mut p, 0);
    run(&mut p, 1);
    assert_eq!(p.save(), 0);
    let saved = p.output.clone();
    point(&mut p, 2);
    p.bytes = saved;
    assert_eq!(p.load(), 0);
    if revive {
        point(&mut p, 0);
    }
    point(&mut p, 1);
    run(&mut p, 1);
    p.shared()
        .sim()
        .unwrap()
        .holding()
        .iter()
        .any(|e| matches!(e.kind, exact_game_core::InputKind::Pointer(_)))
}

#[test]
fn hovering_after_loading_a_released_contact_cannot_drag() {
    assert!(!restored_contact(false));
}
#[cfg(debug_assertions)]
#[test]
fn restoring_the_saved_down_creates_a_phantom_drag() {
    assert!(restored_contact(true));
}

#[test]
fn pending_travel_does_not_change_a_pages_save() {
    let mut p = page();
    let world = p.shared().save().unwrap();
    assert_eq!(devices::lock(&mut p, true), 0);
    assert_eq!(devices::motion(&mut p, [100.0, 0.0]), 0);
    assert_eq!(p.save(), 0);
    assert!(world == p.output, "save differs from the world's bytes");
}

fn wheel_steps(send: impl FnOnce(&mut exact_game_web::Session)) -> usize {
    use exact_game_core::{InputKind, Player};
    let mut p = page();
    let mut b = bindings();
    b.bind_action(Player(0), "cycle", "WheelDown").unwrap();
    p.shared().rebind(b).unwrap();
    assert_eq!(devices::lock(&mut p, true), 0);
    let _record = p.shared().sim().unwrap().record_inputs();
    send(&mut p);
    run(&mut p, 1);
    p.shared()
        .sim()
        .unwrap()
        .inputs_queued(0)
        .unwrap()
        .iter()
        .filter(|(_, e)| matches!(&e.kind,InputKind::Pressed(n) if n=="cycle"))
        .count()
}

#[test]
fn local_wheel_accumulates_fractional_travel_without_a_lock() {
    let steps = wheel_steps(|p| {
        assert!(p.shared().wants_canvas_wheel());
        assert_eq!(devices::lock(p, false), 0);
        assert_eq!(devices::focus(p, false), 0);
        assert_eq!(devices::wheel_scaled(p, [0., 8.], [1., 1.]), 0);
        assert_eq!(devices::canvas_wheel(p, [0., 4.], [1. / 16., 1. / 16.]), 0);
        assert_eq!(devices::canvas_wheel(p, [0., 0.75], [1., 1.]), 0);
    });
    assert_eq!(steps, 1);
    let mut p = page();
    assert!(!p.shared().wants_canvas_wheel());
}

#[test]
fn wheel_travel_axis_records_a_signed_pulse_beside_directional_actions() {
    use exact_game_core::{InputKind, Player};

    let journal = |parts: &[([f64; 2], [f64; 2])], captured: bool| {
        let mut game = page();
        let mut table = bindings();
        table
            .bind_axis(Player(0), "zoom", "WheelTravel", Default::default())
            .unwrap();
        assert!(table.wants_wheel(Player(0)));
        assert_eq!(
            exact_game_input::Bindings::parse(&table.to_text()).unwrap(),
            table
        );
        table.bind_action(Player(0), "cycle", "WheelDown").unwrap();
        game.shared().rebind(table).unwrap();
        let _record = game.shared().sim().unwrap().record_inputs();
        assert_eq!(devices::pointer(&mut game, [20., 30.], [0., 0.], 0), 0);
        if captured {
            assert_eq!(devices::lock(&mut game, true), 0);
        }
        for (delta, factor) in parts {
            if captured {
                game.shared().wheel_pixels(*delta, 1. / factor[0]).unwrap();
            } else {
                assert_eq!(devices::canvas_wheel(&mut game, *delta, *factor), 0);
            }
        }
        run(&mut game, 1);
        let events = game.shared().sim().unwrap().inputs_queued(0).unwrap();
        assert!(events
            .iter()
            .any(|(_, e)| matches!(e.kind, InputKind::Pointer(_))));
        let mut replay = support::field(Args::default());
        for (_, event) in &events {
            replay.input(event.clone()).unwrap();
        }
        for _ in 0..2 {
            replay.advance(1, &Default::default());
            assert_eq!(replay.hash(), game.shared().hash().unwrap());
            run(&mut game, 1);
        }
        events
            .into_iter()
            .filter_map(|(_, event)| match &event.kind {
                InputKind::Axis(name, _) if name == "zoom" => Some(event),
                InputKind::Pressed(name) | InputKind::Released(name) if name == "cycle" => {
                    Some(event)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let canvas = |parts: &[([f64; 2], [f64; 2])]| journal(parts, false);
    let pixels = canvas(&[([0., 100.], [1. / 16.; 2])]);
    let lines = canvas(&[([0., 7.], [1.; 2]), ([0., -0.75], [1.; 2])]);
    let page = canvas(&[([0., 0.125], [50.; 2])]);
    assert_eq!(pixels, lines);
    assert_eq!(pixels, page);
    assert_eq!(pixels, journal(&[([0., 100.], [1. / 16.; 2])], true));
    let axis = |events: &[exact_game_core::InputEvent]| {
        events
            .iter()
            .filter_map(|e| match e.kind {
                InputKind::Axis(_, value) => Some((e.at.0, value)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let zoom = axis(&pixels);
    assert_eq!(zoom.len(), 2);
    assert_eq!(zoom[0].1, [0., -6.25]);
    assert_eq!(zoom[1], (zoom[0].0 + 1, [0.; 2]));
    assert_eq!(
        pixels
            .iter()
            .filter(|e| matches!(e.kind, InputKind::Pressed(_)))
            .count(),
        1
    );
    let fine = canvas(&[([-0.25, -0.5], [1.; 2])]);
    assert_eq!(axis(&fine)[0].1, [-0.25, 0.5]);
    assert_eq!(fine.len(), 2);
    assert!(canvas(&[([0., 1.], [1.; 2]), ([0., -1.], [1.; 2])]).is_empty());
}

#[test]
fn mixed_wheel_partitions_at_one_and_a_half_scale() {
    for parts in [
        vec![(12., 24.), (0.5, 1.)],
        vec![(2., 24.), (0.5, 1.), (10., 24.)],
    ] {
        assert_eq!(
            wheel_steps(|p| {
                for &(v, distance) in &parts {
                    p.shared().wheel_pixels([0., v], distance).unwrap();
                }
            }),
            1,
            "{parts:?}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn rounding_the_retained_balance_at_each_unit_change_loses_the_mixed_step() {
    let first = 2.0 / 24.0;
    let lines = 0.5 + first;
    let remainder = first - (lines - 0.5);
    // Both parts of the balance make a round trip to pixels before the last callback.
    let steps = wheel_steps(|page| {
        for pixels in [lines * 24.0, remainder * 24.0, 10.0] {
            page.shared().wheel_pixels([0.0, pixels], 24.0).unwrap();
        }
    });
    assert_eq!(steps, 0);
}

fn page_steps(pages: &[f64], round_products: bool) -> usize {
    wheel_steps(|p| {
        for (y, factor) in pages.iter().map(|&v| (v, 37.5)).chain([(6.625, 1. / 16.)]) {
            let status = if round_products {
                devices::wheel(p, [0., y * factor])
            } else {
                devices::wheel_scaled(p, [0., y], [50., factor])
            };
            assert_eq!(status, 0);
        }
    })
}
#[test]
fn split_page_callbacks_reach_one_step_on_a_six_hundred_pixel_canvas() {
    for pages in [&[0.015625][..], &[0.004, 0.011625]] {
        assert_eq!(page_steps(pages, false), 1);
    }
}
#[cfg(debug_assertions)]
#[test]
fn rounding_each_page_product_loses_a_step() {
    assert_eq!(page_steps(&[0.004, 0.011625], true), 0);
}
