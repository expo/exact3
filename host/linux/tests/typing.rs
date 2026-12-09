//! A keyboard to type on (LLP 1231 D10), by the cases exact2 holds its own keyboard to
//! (`host/painted/src/presenter/shortcuts.rs` and `keyboard_tests.rs`): chords, Tab's
//! order, what a field keeps, and what Enter, Space and Escape do.
mod support;
use exact_linux::keys::chord_matches;
use exact_linux::{After, Held, Host, Keys};
use support::text;
use support::KEYPAD;

/// Linux key codes (`linux/input-event-codes.h`).
const SHIFT: u32 = 42;
const CONTROL: u32 = 29;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const SPACE: u32 = 57;
const ESCAPE: u32 = 1;
const BACKSPACE: u32 = 14;
const DOWN: u32 = 108;
const END: u32 = 107;
const HOME: u32 = 102;
const PAGE_DOWN: u32 = 109;
const D: u32 = 32;
const H: u32 = 35;
const I: u32 = 23;
const S: u32 = 31;
const Z: u32 = 44;
const ONE: u32 = 2;

/// A form: two fields, a button with a plain chord and one with a Control chord, a
/// disabled button, and a dialog.
const FORM: &str = r#"component App
  state name = ""
  state log = ""
  action rename(v: string)
    name = v
  action save
    log = `${log}save;`
  action bold
    log = `${log}bold;`
  action go
    log = `${log}go;`
  action ask
    showModal("sure")
  action yes
    log = `${log}yes;`
    close("sure")
  view
    column gap=4 padding=8
      input value=name input=rename aria-label="Name" testId="name"
      input aria-label="Note" testId="note"
      button "Go" press=go testId="go"
      button "Off" press=go disabled=true testId="off"
      button "Save" press=save aria-keyshortcuts="Control+S" testId="save"
      button "Bold" press=bold aria-keyshortcuts="s" testId="bold"
      button "Ask" press=ask aria-keyshortcuts="Control+D" testId="ask"
      text name testId="shown"
      text log testId="log"
      dialog id="sure" width=160 padding=8
        button "Yes" press=yes testId="yes"
"#;

fn boot(source: &str) -> Host {
    let mut host = support::boot(source, (320, 400));
    host.keys_are(Keys::Keyboard);
    host
}

/// Strike a key by its code, lift it, and show the frame that follows.
fn strike(host: &mut Host, code: u32) -> After {
    let after = host.key_down(code, false).unwrap();
    host.key_up(code);
    host.frame().unwrap();
    after
}

/// Strike `code` with the modifier `with` held.
fn chord(host: &mut Host, with: u32, code: u32) -> After {
    host.key_down(with, false).unwrap();
    let after = strike(host, code);
    host.key_up(with);
    after
}

fn focused(host: &Host) -> String {
    let meta = host
        .focus()
        .and_then(|focus| host.companion().nodes.get(&focus));
    meta.and_then(|m| m.test_id.clone()).unwrap_or_default()
}

fn tab(host: &mut Host) -> String {
    strike(host, TAB);
    focused(host)
}

fn focus(host: &mut Host, name: &str) {
    host.set_focus(host.find(name));
    host.frame().unwrap();
}

#[test]
fn chords_are_arias_spelling_matched_as_the_web_matches_them() {
    let held = |meta: bool, control: bool, alt: bool, shift: bool| Held {
        shift,
        control,
        alt,
        meta,
    };
    let none = Held::default();
    assert!(chord_matches(
        "Control+V",
        "v",
        held(false, true, false, false)
    ));
    assert!(!chord_matches("Control+V", "v", none));
    assert!(!chord_matches(
        "Control+V",
        "v",
        held(false, true, false, true)
    ));
    assert!(chord_matches(
        "Meta++",
        "+",
        held(true, false, false, false)
    ));
    assert!(chord_matches(
        "Control+Plus",
        "+",
        held(false, true, false, false)
    ));
    assert!(chord_matches("+", "+", none));
    assert!(chord_matches("F13", "F13", none));
    assert!(chord_matches("F24", "F24", none));
    assert!(!chord_matches("F36", "F36", none));
    assert!(chord_matches(
        "Shift+ArrowDown",
        "ArrowDown",
        held(false, false, false, true)
    ));
    assert!(chord_matches("Space", " ", none));
    assert!(!chord_matches("Hyper+K", "k", none));
    assert!(!chord_matches("Volume", "Volume", none));
}

#[test]
fn tab_moves_the_focus_in_the_pages_order_and_shift_tab_back() {
    let mut host = boot(FORM);
    let mut seen = Vec::new();
    for _ in 0..7 {
        seen.push(tab(&mut host));
    }
    // The disabled button is no stop; a button with a key of its own is one, as on the
    // web; and after the last stop comes the first.
    assert_eq!(seen, ["name", "note", "go", "save", "bold", "ask", "name"]);
    chord(&mut host, SHIFT, TAB);
    assert_eq!(
        focused(&host),
        "ask",
        "Shift+Tab from the first goes to the last"
    );
    chord(&mut host, SHIFT, TAB);
    assert_eq!(focused(&host), "bold");
}

#[test]
fn tab_from_a_focus_that_is_no_stop_goes_on_from_its_place() {
    let mut host = boot(FORM);
    focus(&mut host, "off");
    assert_eq!(
        tab(&mut host),
        "save",
        "the next stop after the disabled button"
    );
    focus(&mut host, "off");
    chord(&mut host, SHIFT, TAB);
    assert_eq!(focused(&host), "go", "and the one before it");
}

#[test]
fn tab_scrolls_the_focus_into_view() {
    let rows: String = (1..=9)
        .map(|n| format!("      button \"Row {n}\" testId=\"row{n}\" height=30\n"))
        .collect();
    let source = format!("component App\n  view\n    scroll height=100 testId=\"port\"\n{rows}");
    let mut host = boot(&source);
    for _ in 0..9 {
        tab(&mut host);
    }
    assert_eq!(focused(&host), "row9");
    let shown = host.presented().unwrap();
    let port = shown.scrollers[0];
    let row = shown
        .controls
        .iter()
        .find(|c| Some(c.node) == host.focus())
        .unwrap();
    assert!(port.offset > 0.0, "the scroller moved: {port:?}");
    assert_eq!(
        row.rect.intersect(port.port),
        row.rect,
        "the focus is in the port"
    );
}

#[test]
fn keys_type_into_the_focused_field_and_backspace_takes_the_last() {
    let mut host = boot(FORM);
    assert_eq!(tab(&mut host), "name");
    chord(&mut host, SHIFT, H);
    strike(&mut host, I);
    chord(&mut host, SHIFT, ONE);
    assert_eq!(
        text(&host, "shown"),
        "Hi!",
        "the page's handler heard each key's text"
    );
    strike(&mut host, BACKSPACE);
    assert_eq!(text(&host, "shown"), "Hi");
    // A field no handler reads keeps what was typed, as the host shows it.
    assert_eq!(tab(&mut host), "note");
    strike(&mut host, Z);
    strike(&mut host, BACKSPACE);
    strike(&mut host, BACKSPACE);
    strike(&mut host, I);
    assert_eq!(text(&host, "shown"), "Hi", "the other field is as it was");
}

#[test]
fn seeded_on_a_keypad_the_same_codes_type_nothing() {
    let mut host = boot(FORM);
    host.keys_are(Keys::Keypad(KEYPAD));
    focus(&mut host, "name");
    strike(&mut host, H);
    strike(&mut host, I);
    assert_eq!(
        text(&host, "shown"),
        "",
        "H and I are no keys of the keypad"
    );
    assert_eq!(
        strike(&mut host, BACKSPACE),
        After::Leave,
        "and Backspace is its Back, with no step left"
    );
}

#[test]
fn a_field_keeps_its_typing_from_a_plain_chord_and_not_from_a_control_chord() {
    let mut host = boot(FORM);
    strike(&mut host, S);
    assert_eq!(
        text(&host, "log"),
        "bold;",
        "with no field focused, S is the button's"
    );
    assert_eq!(tab(&mut host), "name");
    strike(&mut host, S);
    assert_eq!(text(&host, "shown"), "s", "in a field S is typed");
    assert_eq!(text(&host, "log"), "bold;");
    chord(&mut host, CONTROL, S);
    assert_eq!(
        text(&host, "log"),
        "bold;save;",
        "Control+S is the button's there too"
    );
    assert_eq!(text(&host, "shown"), "s", "and types nothing");
}

#[test]
fn a_chord_is_its_modifiers_exactly_and_a_held_one_presses_once() {
    let mut host = boot(FORM);
    host.key_down(CONTROL, false).unwrap();
    host.key_down(SHIFT, false).unwrap();
    strike(&mut host, S);
    assert_eq!(
        text(&host, "log"),
        "",
        "Control+Shift+S is neither button's chord"
    );
    host.key_up(SHIFT);
    host.key_down(S, false).unwrap();
    host.key_down(S, true).unwrap();
    host.key_down(S, true).unwrap();
    host.key_up(S);
    host.key_up(CONTROL);
    assert_eq!(text(&host, "log"), "save;", "a repeat is not a press");
}

#[test]
fn modifiers_held_as_the_keyboard_arrives_count_and_are_let_go_as_it_leaves() {
    let mut host = boot(FORM);
    host.keys_held(&[CONTROL, H]);
    strike(&mut host, S);
    assert_eq!(text(&host, "log"), "save;");
    host.keys_held(&[]);
    strike(&mut host, S);
    assert_eq!(text(&host, "log"), "save;bold;");
}

#[test]
fn enter_and_space_press_the_focused_button_and_not_another_buttons_chord() {
    let source = FORM.replace("aria-keyshortcuts=\"s\"", "aria-keyshortcuts=\"Space\"");
    let mut host = boot(&source);
    strike(&mut host, SPACE);
    assert_eq!(
        text(&host, "log"),
        "bold;",
        "with no focus, Space is the chord's"
    );
    focus(&mut host, "go");
    strike(&mut host, SPACE);
    strike(&mut host, ENTER);
    assert_eq!(text(&host, "log"), "bold;go;go;");
    host.key_down(ENTER, true).unwrap();
    assert_eq!(
        text(&host, "log"),
        "bold;go;go;",
        "a held Enter presses once"
    );
}

#[test]
fn escape_dismisses_a_dialog_and_does_not_close_the_app() {
    let mut host = boot(FORM);
    assert_eq!(strike(&mut host, ESCAPE), After::Stay, "a window stays");
    focus(&mut host, "ask");
    strike(&mut host, ENTER);
    assert_eq!(host.companion().open_modals, ["sure"]);
    assert_eq!(
        tab(&mut host),
        "yes",
        "Tab stops only at what the dialog shows"
    );
    assert_eq!(tab(&mut host), "yes");
    assert_eq!(strike(&mut host, ESCAPE), After::Stay);
    assert!(host.companion().open_modals.is_empty());
}

#[test]
fn a_focus_behind_an_open_dialog_takes_no_key() {
    let mut host = boot(FORM);
    assert_eq!(tab(&mut host), "name");
    chord(&mut host, CONTROL, D);
    assert_eq!(host.companion().open_modals, ["sure"]);
    strike(&mut host, I);
    strike(&mut host, BACKSPACE);
    assert_eq!(
        text(&host, "shown"),
        "",
        "the field behind the dialog is not typed into"
    );
    focus(&mut host, "go");
    strike(&mut host, ENTER);
    assert_eq!(text(&host, "log"), "", "nor is a button behind it pressed");
    host.keys_are(Keys::Keypad(KEYPAD));
    host.key(exact_linux::Key::Ok).unwrap();
    assert_eq!(text(&host, "log"), "", "by a keypad's Ok either");
}

#[test]
fn the_arrows_and_the_paging_keys_scroll_and_move_no_focus() {
    let rows: String = (1..=20)
        .map(|n| format!("      text \"Row {n}\"\n"))
        .collect();
    let source = format!("component App\n  view\n    scroll height=100 testId=\"port\"\n{rows}");
    let mut host = boot(&source);
    let offset = |host: &Host| host.presented().unwrap().scrollers[0].offset;
    strike(&mut host, DOWN);
    assert_eq!((offset(&host), host.focus()), (18.0, None), "a line");
    strike(&mut host, PAGE_DOWN);
    assert_eq!(offset(&host), 18.0 + 100.0 - 18.0, "a port less a line");
    strike(&mut host, END);
    let content = host.presented().unwrap().scrollers[0].content;
    assert!(content > 300.0, "twenty lines: {content}");
    assert_eq!(offset(&host), content - 100.0, "the content's end");
    strike(&mut host, HOME);
    assert_eq!(offset(&host), 0.0);
}

#[test]
fn a_focused_field_shows_where_the_next_key_goes() {
    let mut host = boot(FORM);
    focus(&mut host, "note");
    let field = |host: &Host| {
        let shown = host.presented().unwrap();
        let control = shown.controls.iter().find(|c| Some(c.node) == host.focus());
        control.unwrap().rect
    };
    // The focused field is ink with the ground's colour for its text: the caret is a
    // column of ground the height of a line less two, at the text's start.
    let rect = field(&host);
    let top = rect.y + (rect.h - 18) / 2 + 1;
    let caret = |host: &Host| {
        let frame = &host.presented().unwrap().frame;
        let ground = |x: i32| (top..top + 16).all(|y| frame.pixel(x, y) == Some(0xffff_ffff));
        let columns: Vec<i32> = (rect.x + 1..rect.x + rect.w - 1)
            .filter(|&x| ground(x))
            .collect();
        columns
    };
    assert_eq!(caret(&host), [rect.x + 4]);
    strike(&mut host, I);
    let after = caret(&host);
    assert!(
        after.len() == 1 && after[0] > rect.x + 5,
        "the caret is past the letter: {after:?}"
    );
    // On a keypad the system's keyboard types, and a field shows no caret.
    host.keys_are(Keys::Keypad(KEYPAD));
    host.frame().unwrap();
    assert_eq!(caret(&host), [0i32; 0]);
}
