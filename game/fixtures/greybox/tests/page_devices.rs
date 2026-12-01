//! The page's half of the device rules, as the shell's calls the worker makes
//! (`exact_game_web::devices`), run here on the page's own session: a key goes
//! through the game's bindings to the world as a window's does, a rebinding from
//! the page moves an action to another key, and a row the shell cannot read is
//! refused before anything changes. Each `seeded_` test is a mutation the check
//! beside it refuses.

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

/// Rows that bind act to F alone, and the walk and jump as they were.
const REBOUND: &str =
    "act KeyF\njump Space\nmove KeyW KeyS KeyA KeyD\nmove ArrowUp ArrowDown ArrowLeft ArrowRight";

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
