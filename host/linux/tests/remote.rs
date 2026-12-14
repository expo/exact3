//! The D-pad's focus (LLP 1115.001.003 D3, D4), by the cases exact2 holds its own
//! remote to (`host/painted/src/presenter/remote_tests.rs`): the same pages, the same
//! keys, the same focus after each.
mod support;
use exact_linux::{After, Direction, Held, Host, Key};
use support::{key, text};

/// Buttons placed by hand: `x` is right of `a` in its row, `y` is nearer but below the
/// row, `minus` (a negative `tabindex`) and `hidden` sit between `a` and `z`, below it.
const PLACED: &str = r#"component App
  state log = ""
  action pressA
    log = `${log}a;`
  action goBack
    log = `${log}back;`
  action heard(key: string)
    log = `${log}${key};`
    if key == "ArrowUp"
      preventDefault()
  view
    box position="relative" width=600 height=400
      button "A" press=pressA keydown=heard testId="a" position="absolute" left=0 top=0 width=100 height=40
      button "X" testId="x" position="absolute" left=300 top=0 width=100 height=40
      button "Y" testId="y" position="absolute" left=160 top=60 width=100 height=40
      box tabindex=-1 testId="minus" position="absolute" left=0 top=60 width=100 height=40
      box tabindex=0 display="none" testId="hidden" position="absolute" left=0 top=120 width=100 height=40
      button "Z" keydown=heard testId="z" position="absolute" left=0 top=180 width=100 height=40
      text log testId="log" position="absolute" left=0 top=360
      button "Back" press=goBack aria-keyshortcuts="Escape" testId="back" position="absolute" left=500 top=340 width=80 height=40
"#;

fn boot(source: &str) -> Host {
    support::boot(source, (600, 400))
}

fn focused(host: &Host) -> String {
    let meta = host
        .focus()
        .and_then(|focus| host.companion().nodes.get(&focus));
    meta.and_then(|m| m.test_id.clone()).unwrap_or_default()
}

fn arrow(host: &mut Host, direction: Direction) -> String {
    key(host, Key::Arrow(direction));
    focused(host)
}

/// Put the focus on the control named `name`, as a page's `focus()` does.
fn focus(host: &mut Host, name: &str) {
    host.set_focus(host.find(name));
    host.frame().unwrap();
    assert_eq!(focused(host), name);
}

#[test]
fn from_no_focus_an_arrow_takes_the_first_stop() {
    let mut host = boot(PLACED);
    assert_eq!(host.focus(), None);
    assert_eq!(arrow(&mut host, Direction::Down), "a");
}

#[test]
fn across_the_row_its_own_node_beats_a_nearer_one_below_it() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    assert_eq!(
        arrow(&mut host, Direction::Right),
        "x",
        "the beam wins across"
    );
    assert_eq!(arrow(&mut host, Direction::Left), "a");
}

#[test]
fn down_skips_a_negative_tab_index_and_a_hidden_node() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    // `minus` is straight below `a` and as near as `y`: as a stop it would win. Skipped,
    // the near diagonal `y` beats `z`, straight down but far (up and down, the search
    // weighs the distance).
    assert_eq!(arrow(&mut host, Direction::Down), "y");
}

#[test]
fn a_bound_tab_index_rejoins_the_stops_after_it_becomes_zero() {
    let page = PLACED
        .replace("state log", "state index = -1\n  state log")
        .replace("action pressA", "action pressA\n    index = 0")
        .replace("box tabindex=-1", "button \"Middle\" tabindex=index");
    let mut host = boot(&page);
    focus(&mut host, "a");
    assert_eq!(arrow(&mut host, Direction::Down), "y");
    focus(&mut host, "a");
    key(&mut host, Key::Ok);
    assert_eq!(arrow(&mut host, Direction::Down), "minus");
}

/// A button with a key of the keypad's own, as each soft key's label is, is reached by
/// that key: the arrows pass it, however long one is held. A button whose chord the
/// keypad cannot strike is reached by the arrows.
#[test]
fn the_arrows_pass_a_button_that_has_its_own_key() {
    let mut host = boot(
        r#"component App
  state log = ""
  action run
    log = `${log}run;`
  view
    column width=600 height=400
      button "One" testId="one" width=100 height=40
      button "Two" testId="two" width=100 height=40
      button "Run" press=run aria-keyshortcuts="b" testId="soft" width=100 height=40
      button "Save" aria-keyshortcuts="Control+S" testId="save" width=100 height=40
      text log testId="log"
"#,
    );
    assert_eq!(arrow(&mut host, Direction::Down), "one");
    assert_eq!(arrow(&mut host, Direction::Down), "two");
    for _ in 0..3 {
        host.repeat(Key::Arrow(Direction::Down)).unwrap();
        host.frame().unwrap();
    }
    assert_eq!(focused(&host), "save", "the soft key's label is no stop");
    key(&mut host, Key::Named("b"));
    assert_eq!(text(&host, "log"), "run;");
}

#[test]
fn at_an_edge_the_focus_stays() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    assert_eq!(arrow(&mut host, Direction::Left), "a", "no wrap");
}

#[test]
fn a_handler_that_prevents_an_arrow_keeps_the_focus() {
    let mut host = boot(PLACED);
    focus(&mut host, "z");
    assert_eq!(arrow(&mut host, Direction::Up), "z");
    assert!(
        text(&host, "log").contains("ArrowUp;"),
        "{}",
        text(&host, "log")
    );
}

#[test]
fn ok_presses_the_focus() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    key(&mut host, Key::Ok);
    assert!(
        text(&host, "log").ends_with("Enter;a;"),
        "{}",
        text(&host, "log")
    );
}

#[test]
fn a_held_arrow_keeps_moving_the_focus() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    key(&mut host, Key::Arrow(Direction::Right));
    assert_eq!(focused(&host), "x");
    host.repeat(Key::Arrow(Direction::Left)).unwrap();
    assert_eq!(focused(&host), "a", "a repeat moves too");
}

#[test]
fn a_held_ok_presses_once_and_a_held_shortcut_presses_once() {
    let mut host = boot(PLACED);
    focus(&mut host, "a");
    key(&mut host, Key::Ok);
    for _ in 0..3 {
        host.repeat(Key::Ok).unwrap();
        host.frame().unwrap();
    }
    assert_eq!(
        text(&host, "log").matches("a;").count(),
        1,
        "{}",
        text(&host, "log")
    );
    key(&mut host, Key::Named("Escape"));
    for _ in 0..3 {
        assert_eq!(host.repeat(Key::Named("Escape")).unwrap(), After::Stay);
        host.frame().unwrap();
    }
    assert_eq!(
        text(&host, "log").matches("back;").count(),
        1,
        "{}",
        text(&host, "log")
    );
}

/// With nothing focused the root's handler hears an arrow first, as it hears any key; a
/// root that prevents it keeps the arrow from taking the first stop. The root is no stop.
#[test]
fn with_nothing_focused_the_root_hears_the_arrow_and_may_keep_it() {
    let mut host = boot(
        r#"component App
  state log = ""
  action heard(key: string)
    log = `${log}${key};`
    if key == "ArrowUp"
      preventDefault()
  view
    column keydown=heard width=600 height=400
      button "A" testId="a" width=100 height=40
      text log testId="log"
"#,
    );
    assert_eq!(
        arrow(&mut host, Direction::Up),
        "",
        "prevented: no stop taken"
    );
    assert_eq!(arrow(&mut host, Direction::Down), "a");
    assert_eq!(text(&host, "log"), "ArrowUp;ArrowDown;");
}

/// A column with a handler is focusable, and none of its controls lies beyond its
/// edges: the arrows reach the controls, not the column.
#[test]
fn the_arrows_reach_the_controls_in_a_focusable_column() {
    let mut host = boot(
        r#"component App
  state log = ""
  action heard(key: string)
    log = `${log}${key};`
  view
    column keydown=heard testId="page" width=600 height=400
      button "One" testId="one" width=100 height=40
      button "Two" testId="two" width=100 height=40
      text log testId="log"
"#,
    );
    assert_eq!(arrow(&mut host, Direction::Down), "one");
    assert_eq!(arrow(&mut host, Direction::Down), "two");
}

/// A button that disables itself when pressed keeps the focus; the arrows still move
/// it off.
#[test]
fn the_arrows_leave_a_control_disabled_under_the_focus() {
    let mut host = boot(
        r#"component App
  state done = false
  action finish
    done = true
  view
    column width=600 height=400
      button "Go" press=finish disabled=done testId="go" width=100 height=40
      button "Next" testId="next" width=100 height=40
"#,
    );
    assert_eq!(arrow(&mut host, Direction::Down), "go");
    key(&mut host, Key::Ok);
    assert_eq!(focused(&host), "go");
    assert_eq!(arrow(&mut host, Direction::Down), "next");
}

/// A key that a shown button's `aria-keyshortcuts` names is that button's: a disabled
/// one takes its key and presses nothing, and a column that declares the chord is no
/// button.
#[test]
fn a_disabled_button_takes_its_key_and_a_column_does_not() {
    let page = |first: &str| {
        format!(
            r#"component App
  state log = ""
  action goBack
    log = `${{log}}back;`
  view
    column width=600 height=400
      {first}
      button "Back" press=goBack aria-keyshortcuts="Escape" testId="back" width=100 height=40
      text log testId="log"
"#
        )
    };
    let mut host = boot(&page(
        r#"column aria-keyshortcuts="Escape" testId="box" width=100 height=40"#,
    ));
    assert_eq!(key(&mut host, Key::Named("Escape")), After::Stay);
    assert_eq!(text(&host, "log"), "back;", "the column is passed over");
    let mut host = boot(&page(
        r#"button "Off" aria-keyshortcuts="Escape" disabled=true testId="off" width=100 height=40"#,
    ));
    assert_eq!(key(&mut host, Key::Named("Escape")), After::Stay);
    assert_eq!(text(&host, "log"), "", "the disabled button keeps the key");
}

#[test]
fn chords_are_arias_spelling_matched_as_the_web_matches_them() {
    let none = Held::default();
    use exact_linux::keys::chord_matches;
    assert!(
        !chord_matches("Control+V", "v", none),
        "no modifier is held"
    );
    assert!(chord_matches("+", "+", none));
    assert!(chord_matches("Plus", "+", none));
    assert!(chord_matches("F13", "F13", none));
    assert!(chord_matches("F24", "F24", none));
    assert!(!chord_matches("F36", "F36", none));
    assert!(chord_matches("Space", " ", none));
    assert!(
        chord_matches("B", "b", none),
        "the key is compared without case"
    );
    assert!(!chord_matches("Hyper+K", "k", none));
    assert!(!chord_matches("Volume", "Volume", none));
}

/// The cases above hold the search to its rules: a search that takes the stop whose
/// centre is nearest, with no beam, sends Right from `a` to the nearer `y` below the row.
#[test]
fn seeded_a_search_by_nearest_centre_is_refused() {
    let mut host = boot(PLACED);
    host.search_with(|_, from, stops| {
        let centre = |r: exact_linux::Rect| (r.x + r.w / 2, r.y + r.h / 2);
        let far = |r: exact_linux::Rect| {
            let (a, b) = (centre(from), centre(r));
            (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)
        };
        stops
            .iter()
            .min_by_key(|stop| far(stop.1))
            .map(|stop| stop.0)
    });
    focus(&mut host, "a");
    assert_ne!(arrow(&mut host, Direction::Right), "x");
}
