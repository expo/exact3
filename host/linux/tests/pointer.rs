//! A pointer and a finger (LLP 1231 D11), by the cases exact2 holds its own presenter to
//! (`host/painted/src/presenter/touch_tests.rs`): what a press focuses and shows, what a
//! tap is and what a pan is, and what the wheel moves.
mod support;
use exact_linux::{Host, Keys, Rect, Typed, TOUCH_SLOP};
use std::cell::RefCell;
use std::rc::Rc;
use support::text;

/// A page: a field, two buttons one over the other's corner, a disabled button, a list
/// of buttons in a scroller with a second scroller inside it, and a dialog.
const PAGE: &str = r#"component App
  state log = ""
  state name = ""
  action rename(v: string)
    name = v
  action press(which: string)
    log = `${log}${which};`
  action ask
    showModal("sure")
  view
    box position="relative" width=320 height=400
      input value=name input=rename aria-label="Name" testId="name" position="absolute" left=10 top=10 width=140 height=30
      button "Under" press=press("under") testId="under" position="absolute" left=10 top=50 width=100 height=40
      button "Over" press=press("over") testId="over" position="absolute" left=90 top=70 width=100 height=40
      button "Off" press=press("off") disabled=true testId="off" position="absolute" left=200 top=50 width=100 height=40
      button "Ask" press=ask testId="ask" position="absolute" left=200 top=10 width=100 height=30
      scroll testId="outer" position="absolute" left=10 top=130 width=300 height=120
        button "Row 1" press=press("row1") testId="row1" height=40
        scroll testId="inner" height=60
          text "a" height=40
          text "b" height=40
          text "c" height=40
        button "Row 2" press=press("row2") testId="row2" height=40
        button "Row 3" press=press("row3") testId="row3" height=40
        button "Row 4" press=press("row4") testId="row4" height=40
      text log testId="log" position="absolute" left=10 top=260
      text name testId="shown" position="absolute" left=10 top=290
      dialog id="sure" width=160 padding=8
        button "Yes" press=press("yes") testId="yes"
"#;

fn boot() -> Host {
    support::boot(PAGE, (320, 400))
}

/// The box the presented frame shows the control named `name` in.
fn shown(host: &Host, name: &str) -> Rect {
    let node = host.find(name).unwrap();
    let controls = &host.presented().unwrap().controls;
    let control = controls.iter().find(|control| control.node == node);
    control
        .unwrap_or_else(|| panic!("`{name}` is not shown"))
        .rect
}

fn centre(host: &Host, name: &str) -> (f32, f32) {
    let rect = shown(host, name);
    (
        rect.x as f32 + rect.w as f32 / 2.0,
        rect.y as f32 + rect.h as f32 / 2.0,
    )
}

fn click(host: &mut Host, at: (f32, f32)) {
    host.pointer_down(at.0, at.1).unwrap();
    host.pointer_up(at.0, at.1).unwrap();
    host.frame().unwrap();
}

fn click_on(host: &mut Host, name: &str) {
    let at = centre(host, name);
    click(host, at);
}

/// A finger down at `from`, moved through each of `through`, and lifted.
fn finger(host: &mut Host, from: (f32, f32), through: &[(f32, f32)]) {
    host.touch_down(1, from.0, from.1);
    for &(x, y) in through {
        host.touch_move(1, x, y).unwrap();
    }
    host.touch_up(1).unwrap();
    host.frame().unwrap();
}

fn focused(host: &Host) -> String {
    let meta = host
        .focus()
        .and_then(|focus| host.companion().nodes.get(&focus));
    meta.and_then(|m| m.test_id.clone()).unwrap_or_default()
}

fn offset(host: &Host, name: &str) -> f32 {
    let node = host.find(name).unwrap();
    let scrollers = &host.presented().unwrap().scrollers;
    scrollers.iter().find(|s| s.node == node).unwrap().offset
}

/// Whether the frame shows the focus on the control named `name`: its ground is ink.
fn ringed(host: &Host, name: &str) -> bool {
    let rect = shown(host, name);
    let frame = &host.presented().unwrap().frame;
    frame.pixel(rect.x + 3, rect.y + 3) == Some(0xff00_0000)
}

#[test]
fn a_click_presses_the_button_under_it_and_a_key_then_shows_the_focus() {
    let mut host = boot();
    let at = centre(&host, "ask");
    host.pointer_down(at.0, at.1).unwrap();
    assert_eq!(
        focused(&host),
        "ask",
        "the focus moves as the button goes down"
    );
    assert!(
        host.companion().open_modals.is_empty(),
        "and the press waits for the lift"
    );
    host.pointer_up(at.0, at.1).unwrap();
    assert_eq!(host.companion().open_modals, ["sure"]);
    let mut host = boot();
    host.keys_are(Keys::Keyboard);
    click_on(&mut host, "under");
    assert_eq!(
        (text(&host, "log").as_str(), focused(&host).as_str()),
        ("under;", "under")
    );
    assert!(
        !ringed(&host, "under"),
        "a focus the pointer placed is not shown"
    );
    host.key_down(42, false).unwrap();
    host.frame().unwrap();
    assert!(!ringed(&host, "under"), "nor by a modifier alone");
    host.key_down(108, false).unwrap();
    host.frame().unwrap();
    assert!(ringed(&host, "under"), "a key shows it");
}

#[test]
fn a_press_that_lifts_off_its_button_presses_nothing() {
    let mut host = boot();
    let (under, off) = (centre(&host, "under"), centre(&host, "ask"));
    host.pointer_down(10.0 + 5.0, 50.0 + 5.0).unwrap();
    host.pointer_up(off.0, off.1).unwrap();
    host.pointer_up(under.0, under.1).unwrap();
    host.frame().unwrap();
    assert_eq!(
        text(&host, "log"),
        "",
        "neither the button left nor the one lifted on"
    );
    assert!(host.companion().open_modals.is_empty());
}

#[test]
fn the_topmost_control_at_a_point_takes_the_click() {
    let mut host = boot();
    click(&mut host, (100.0, 80.0));
    assert_eq!(
        text(&host, "log"),
        "over;",
        "where two overlap, the one painted last"
    );
    click(&mut host, (20.0, 60.0));
    assert_eq!(text(&host, "log"), "over;under;");
}

#[test]
fn a_click_on_a_field_shows_its_focus_and_one_on_nothing_takes_the_focus_away() {
    let mut host = boot();
    host.keys_are(Keys::Keyboard);
    click_on(&mut host, "name");
    assert_eq!(focused(&host), "name");
    assert!(
        ringed(&host, "name"),
        "a field shows the focus a pointer gave it"
    );
    host.key_down(23, false).unwrap();
    host.frame().unwrap();
    assert_eq!(text(&host, "shown"), "i", "and the keys type into it");
    click(&mut host, (300.0, 380.0));
    assert_eq!(host.focus(), None);
}

#[test]
fn a_disabled_button_takes_no_click_and_leaves_the_focus() {
    let mut host = boot();
    click_on(&mut host, "under");
    click_on(&mut host, "off");
    assert_eq!(
        (text(&host, "log").as_str(), focused(&host).as_str()),
        ("under;", "under")
    );
}

#[test]
fn a_click_reaches_only_what_an_open_dialog_shows() {
    let mut host = boot();
    click_on(&mut host, "ask");
    assert_eq!(host.companion().open_modals, ["sure"]);
    click(&mut host, (20.0, 60.0));
    assert_eq!(text(&host, "log"), "", "the page behind takes no click");
    click_on(&mut host, "yes");
    assert_eq!(text(&host, "log"), "yes;");
}

#[test]
fn a_tap_that_drifts_inside_the_slop_still_presses_at_its_lift() {
    let mut host = boot();
    let at = centre(&host, "under");
    host.touch_down(1, at.0, at.1);
    host.touch_move(1, at.0 + 3.0, at.1 + 4.0).unwrap();
    assert_eq!(
        (text(&host, "log").as_str(), host.focus()),
        ("", None),
        "nothing until the lift"
    );
    // A drift that leaves the button and stays in the slop is still that button's tap.
    host.touch_move(1, at.0, at.1 + TOUCH_SLOP).unwrap();
    host.touch_up(1).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (text(&host, "log").as_str(), focused(&host).as_str()),
        ("under;", "under")
    );
    assert!(!ringed(&host, "under"));
}

#[test]
fn seeded_with_no_slop_a_drifting_tap_presses_nothing() {
    let mut host = boot();
    host.slop_with(0.0);
    let at = centre(&host, "under");
    finger(&mut host, at, &[(at.0 + 3.0, at.1 + 4.0)]);
    assert_eq!(text(&host, "log"), "");
}

#[test]
fn a_pan_moves_its_scroller_and_neither_presses_nor_focuses_the_button_it_began_on() {
    let mut host = boot();
    let at = centre(&host, "row1");
    // The first move past the slop begins the pan, and the scroller follows from there.
    finger(&mut host, at, &[(at.0, at.1 - 12.0), (at.0, at.1 - 42.0)]);
    assert_eq!(offset(&host, "outer"), 30.0);
    assert_eq!((text(&host, "log").as_str(), host.focus()), ("", None));
    finger(&mut host, at, &[(at.0, at.1 + 12.0), (at.0, at.1 + 200.0)]);
    assert_eq!(
        offset(&host, "outer"),
        0.0,
        "and stops at its content's start"
    );
}

#[test]
fn a_pan_and_the_wheel_move_the_innermost_scroller_that_can_move_that_way() {
    let mut host = boot();
    let inner = shown_port(&host, "inner");
    let at = (inner.x as f32 + 20.0, inner.y as f32 + 30.0);
    host.wheel(at.0, at.1, 25.0).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (25.0, 0.0)
    );
    host.wheel(at.0, at.1, 500.0).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (60.0, 0.0),
        "to its end"
    );
    // At its end the inner scroller has no room that way, and the outer one moves.
    host.wheel(at.0, at.1, 25.0).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (60.0, 25.0)
    );
    host.wheel(at.0, at.1 - 25.0, -10.0).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (50.0, 25.0),
        "back up"
    );
    let inner = shown_port(&host, "inner");
    let at = (inner.x as f32 + 20.0, inner.y as f32 + 30.0);
    finger(&mut host, at, &[(at.0, at.1 + 10.0), (at.0, at.1 + 30.0)]);
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (30.0, 25.0)
    );
    host.wheel(5.0, 5.0, 40.0).unwrap();
    host.frame().unwrap();
    assert_eq!(
        (offset(&host, "inner"), offset(&host, "outer")),
        (30.0, 25.0),
        "no scroller there"
    );
}

fn shown_port(host: &Host, name: &str) -> Rect {
    let node = host.find(name).unwrap();
    let scrollers = &host.presented().unwrap().scrollers;
    scrollers.iter().find(|s| s.node == node).unwrap().port
}

#[test]
fn a_second_finger_is_not_followed_and_a_finger_taken_away_presses_nothing() {
    let mut host = boot();
    let (under, ask) = (centre(&host, "under"), centre(&host, "ask"));
    host.touch_down(1, under.0, under.1);
    host.touch_down(2, ask.0, ask.1);
    host.touch_up(2).unwrap();
    assert!(
        host.companion().open_modals.is_empty(),
        "the second finger taps nothing"
    );
    host.touch_up(1).unwrap();
    assert_eq!(text(&host, "log"), "under;");
    host.touch_down(3, under.0, under.1);
    host.touch_cancel();
    host.touch_up(3).unwrap();
    assert_eq!(text(&host, "log"), "under;");
}

#[test]
fn on_a_keypad_a_tap_on_a_field_asks_the_systems_keyboard() {
    let mut host = boot();
    let asked: Rc<RefCell<Vec<(String, Typed)>>> = Rc::default();
    let record = asked.clone();
    host.keyboard_with(Box::new(move |title, _, typed| {
        record.borrow_mut().push((title.to_string(), typed));
    }));
    let at = centre(&host, "name");
    finger(&mut host, at, &[]);
    assert_eq!(asked.borrow().len(), 1);
    assert_eq!(asked.borrow()[0].0, "Name");
    let (_, typed) = asked.borrow_mut().pop().unwrap();
    typed.give(Some("flipper".into()));
    host.settle().unwrap();
    assert_eq!(text(&host, "shown"), "flipper");
    // With a keyboard to type on, the field is typed into and the system is not asked.
    host.keys_are(Keys::Keyboard);
    host.frame().unwrap();
    finger(&mut host, at, &[]);
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_press_repaints_only_when_the_visible_focus_changes() {
    let mut host = boot();
    let (x, y) = centre(&host, "ask");
    host.pointer_down(x, y).unwrap();
    assert_eq!(focused(&host), "ask");
    assert!(!host.stale(), "a hidden focus should not cost a frame");
    assert_eq!(host.stage().frame, host.presented().unwrap().frame);
    host.pointer_leave();

    let (fx, fy) = centre(&host, "name");
    host.pointer_down(fx, fy).unwrap();
    assert!(host.stale(), "a field shows its focus");
    host.frame().unwrap();
    host.pointer_down(fx, fy).unwrap();
    assert!(!host.stale(), "the same field is still focused");
    host.pointer_down(x, y).unwrap();
    assert!(host.stale(), "remove the field's focus");
    host.pointer_down(x, y).unwrap();
    assert!(host.stale(), "a second press must preserve pending work");
    host.frame().unwrap();

    host.keys_are(Keys::Keyboard);
    host.key_down(108, false).unwrap();
    host.frame().unwrap();
    assert!(ringed(&host, "ask"));
    host.pointer_down(x, y).unwrap();
    assert!(host.stale(), "remove the keyboard focus ring");
    host.frame().unwrap();
    assert!(!ringed(&host, "ask"));
}

#[test]
fn seeded_nested_wheel_retargets_each_turn_at_the_inner_limit() {
    let mut host = boot();
    let inner = shown_port(&host, "inner");
    let x = inner.x as f32 + 20.;
    let y = inner.y as f32 + 30.;
    for (step, outer) in [(25., 0.), (500., 0.), (25., 25.)] {
        let more = std::iter::from_fn(|| panic!("read past a nested port"));
        host.wheel_series(x, y, step, more).unwrap();
        host.frame().unwrap();
        assert_eq!(offset(&host, "outer"), outer);
    }
    assert_eq!(offset(&host, "inner"), 60.);
}
