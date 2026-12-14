//! Regression tests for `host/terminal` fixes:
//! - VT / OSC 8 escape sanitization (URLs, paste, fields, reload overlay)
//! - Overlay single-cell overflow and background fill
//! - `white-space: pre` vs `nowrap`
//! - Post-flush arming and un-flushed revision retention (`pending_ack`)
//! - Authored `inert=true` visibility, hit-testing, and modal Tab scope
//! - Pure `scrollBy` / `scrollIntoView` / `focus` generation bumps and `Event::Scroll` on wheel/Home/End
//! - Unmounted field pruning and nested `scroll_node_into_view`
//! - Hot-reload live images, `Inline` query cap, and CRLF multiline editing

use exact_engine_api::Ticket;
use exact_plan::{Plan, Value};
use exact_terminal::image::Decoded;
use exact_terminal::inline::Inline;
use exact_terminal::reload::{render_overlay_grid, OverlayTone};
use exact_terminal::{CallHandler, Host, Key, Mode, MouseEvent, MouseKind, Vt};
use std::collections::HashMap;

fn compile_terminal(src: &str) -> Plan {
    contract::compile_terminal(src).expect("compile terminal contract")
}

#[test]
fn overlay_grid_clips_to_cols_strips_controls_and_fills_row_background() {
    let long = format!("ERR \x1b]52;c;AAAA\x07 {}", "x".repeat(40));
    let details = vec!["line\x1b[31mred\x07\nignored".to_string()];
    let g = render_overlay_grid(12, OverlayTone::Error, &long, &details, 3).expect("overlay");
    assert_eq!((g.cols, g.rows), (12, 2));
    for y in 0..g.rows {
        let sgr = g.row_sgr(y);
        assert!(!sgr.contains("\x1b]52;"), "OSC 52 leaked: {sgr:?}");
        assert!(!sgr.contains('\x07'), "BEL leaked: {sgr:?}");
        assert!(!sgr.contains("\x1b[31m"), "CSI leaked: {sgr:?}");
        // Every column must hold a single cell (no multi-char string stuffed into col 0).
        for x in 0..g.cols {
            assert!(
                g.cell(x, y).text.chars().count() <= 1,
                "cell ({x},{y}) held overflow text {:?}",
                g.cell(x, y).text
            );
            assert!(
                g.cell(x, y).style.bg.is_some(),
                "cell ({x},{y}) missing overlay bg"
            );
        }
    }
    // Short headline leaves remaining cells as spaces with overlay background, not empty continuations.
    let short = render_overlay_grid(10, OverlayTone::Info, "ok", &[], 2).expect("short overlay");
    assert_eq!(short.cell(0, 0).text, "o");
    assert_eq!(short.cell(1, 0).text, "k");
    for x in 2..10 {
        assert_eq!(short.cell(x, 0).text, " ");
        assert!(short.cell(x, 0).style.bg.is_some());
    }
}

#[test]
fn vt_osc8_and_paste_strip_control_sequences_end_to_end() {
    let src = r#"
component App
  state textVal = ""
  action setText(v: string)
    textVal = v
  view
    column width="100%" height="100%"
      link href="https://evil.example/\u001b]52;c;AAAA\u0007" testId="bad-link"
        text "Click"
      input id="inp" value=textVal input=setText aria-label="In" testId="inp"
"#;
    let mut host = Host::boot(compile_terminal(src), "/", (), (), Mode::Fullscreen, 40, 6).unwrap();
    let _ = host.frame();
    let inp = host.find_by_id("inp").unwrap();
    host.handle_paste("ok\x1b]52;c;BBBB\x07!\u{009b}2J")
        .unwrap();
    let painted = host.frame();
    let diff = painted.grid.diff(None);
    assert!(
        !diff.contains("\x1b]52;"),
        "OSC 52 leaked into diff: {diff:?}"
    );
    assert!(
        !diff.contains("\x1b]8;;"),
        "unsafe OSC 8 link leaked into diff: {diff:?}"
    );
    assert!(!diff.contains('\x07'), "BEL leaked into diff: {diff:?}");
    assert!(
        !diff.contains('\u{009b}'),
        "C1 CSI leaked into diff: {diff:?}"
    );
    assert_eq!(
        host.companion()
            .nodes
            .get(&inp)
            .and_then(|m| m.value.as_deref()),
        Some("ok]52;c;BBBB!2J")
    );
}

#[test]
fn premature_ack_held_and_unarmed_controls_and_modals_ignore_typed_ahead_keys() {
    let src = r#"
component App
  state stage = 0
  state fired = 0
  state canceled = 0
  action next
    stage = stage + 1
  action openDlg
    showModal("confirm")
  action confirmFire
    fired = fired + 1
    close("confirm")
  action onCancel
    canceled = canceled + 1
  view
    column width="100%" height="100%"
      button id="next" press=next aria-keyshortcuts="n" testId="next"
        text `stage=${stage}`
      button id="open" press=openDlg aria-keyshortcuts="o" testId="open"
        text "Open"
      text `fired=${fired} canceled=${canceled}` testId="status"
      dialog id="confirm" cancel=onCancel width="30ch" height="6lh"
        button id="yes" press=confirmFire testId="yes"
          text "Confirm"
"#;
    let mut host =
        Host::boot(compile_terminal(src), "/", (), (), Mode::Fullscreen, 50, 10).unwrap();
    let _ = host.frame();

    // First key dirties the scene and leaves `pending_ack` set until flush.
    host.handle_key(Key::Char('n')).unwrap();
    assert!(
        host.has_pending_ack(),
        "revision must stay unacknowledged before flush"
    );
    // A second settle before flush must NOT prematurely acknowledge the unshown revision.
    host.settle().unwrap();
    assert!(
        host.has_pending_ack(),
        "second settle() before commit_presented must not clear pending_ack"
    );
    let _ = host.frame();
    assert!(!host.has_pending_ack());

    // Open modal without flushing: neither Enter nor Escape may act on the unshown modal/button.
    host.handle_key(Key::Char('o')).unwrap();
    let yes = host.find_by_id("yes").unwrap();
    assert!(
        !host.is_armed(yes),
        "modal button must be unarmed before flush"
    );
    host.handle_key(Key::Named("Enter")).unwrap();
    host.handle_key(Key::Named("Escape")).unwrap();
    let screen = host.frame().grid.text();
    assert!(
        screen.contains("Confirm"),
        "typed-ahead Escape/Enter must not dismiss or trigger unshown modal:\n{screen}"
    );
    let status = host.find_by_test_id("status").unwrap();
    assert_eq!(
        host.snapshot()
            .row::<exact_scene::Text>(status)
            .map(|(_, t)| t.as_str()),
        Some("fired=0 canceled=0"),
        "unarmed modal button must not fire:\n{screen}"
    );

    // After flush, the modal button is armed and Enter activates it.
    assert!(host.is_armed(yes));
    host.handle_key(Key::Named("Enter")).unwrap();
    let after = host.frame().grid.text();
    assert!(
        after.contains("fired=1 canceled=0"),
        "armed modal button must fire after flush:\n{after}"
    );
}

#[test]
fn inert_container_keeps_descendants_visible_blocks_hits_and_blocks_modal_tab() {
    let src = r#"
component App
  state clicks = 0
  action openDlg
    showModal("dlg")
  action hit
    clicks = clicks + 1
  view
    column width="100%" height="100%"
      column inert=true width="100%"
        button id="child-btn" press=hit testId="child-btn"
          text "VisibleInertChild"
      button id="leaf-inert" inert=true press=hit testId="leaf-inert"
        text "InertLeaf"
      button id="live-btn" press=openDlg aria-keyshortcuts="m" testId="live-btn"
        text "OpenModal"
      dialog id="dlg" width="30ch" height="6lh"
        column width="100%"
          button id="modal-inert" inert=true press=hit testId="modal-inert"
            text "ModalInert"
          button id="modal-live" press=hit testId="modal-live"
            text "ModalLive"
"#;
    let mut host =
        Host::boot(compile_terminal(src), "/", (), (), Mode::Fullscreen, 50, 12).unwrap();
    let painted = host.frame().clone();
    let screen = painted.grid.text();
    assert!(
        screen.contains("VisibleInertChild"),
        "descendant of inert=true container must still render:\n{screen}"
    );
    assert!(
        screen.contains("InertLeaf"),
        "leaf inert=true button must still render:\n{screen}"
    );
    let child_btn = host.find_by_id("child-btn").unwrap();
    let leaf_inert = host.find_by_id("leaf-inert").unwrap();
    assert!(
        !painted
            .hits
            .iter()
            .any(|&(id, _)| id == child_btn || id == leaf_inert),
        "inert controls must not enter painted.hits: {:?}",
        painted.hits
    );
    assert!(
        host.document_rows() >= 3,
        "document_rows must include visible inert containers"
    );

    // Open modal and check Tab / focusable_order excludes inert controls inside the modal.
    host.handle_key(Key::Char('m')).unwrap();
    let _ = host.frame();
    let modal_inert = host.find_by_id("modal-inert").unwrap();
    let modal_live = host.find_by_id("modal-live").unwrap();
    let order = host.focusable_order();
    assert!(
        !order.contains(&modal_inert) && order.contains(&modal_live),
        "modal focusable_order must exclude inert controls: {order:?}"
    );
    host.handle_key(Key::Named("Tab")).unwrap();
    assert_eq!(host.focused(), Some(modal_live));
}

#[test]
fn negative_index_keeps_explicit_focus_and_can_rejoin_traversal() {
    let src = r#"component App
  state index = -1
  action jump
    focus("middle")
  action include
    index = 0
  view
    column
      button "First" id="first" press=jump
      button "Middle" id="middle" tabindex=index press=include
      button "Last" id="last"
"#;
    let mut host =
        Host::boot(compile_terminal(src), "/", (), (), Mode::Fullscreen, 50, 12).unwrap();
    host.frame();
    for (key, target) in [
        (Key::Named("Tab"), "last"),
        (Key::BackTab, "first"),
        (Key::Named("Enter"), "middle"),
        (Key::Named("Tab"), "last"),
        (Key::Named("ArrowUp"), "first"),
        (Key::Named("Enter"), "middle"),
        (Key::Named("Enter"), "middle"),
        (Key::BackTab, "first"),
        (Key::Named("Tab"), "middle"),
    ] {
        host.handle_key(key).unwrap();
        host.frame();
        assert_eq!(
            host.focused(),
            Some(host.find_by_id(target).unwrap()),
            "{target}"
        );
    }
}

#[test]
fn pure_scroll_and_focus_commands_bump_generation_and_wheel_end_post_scroll_event() {
    let items: String = (1..=20)
        .map(|i| format!("        text \"Row {i}\" id=\"row-{i}\"\n"))
        .collect();
    let src = format!(
        r#"
component App
  state scrollCount = 0
  action doScrollBy
    scrollBy("scroller", 0, 16)
  action doScrollIntoView(k: string)
    if k == "v"
      scrollIntoView("row-18", block="end")
  action doFocus
    focus("b2")
  action onScroll(scrollLeft: number, scrollTop: number)
    scrollCount = scrollCount + 1
  view
    column keydown=doScrollIntoView width="100%" height="100%"
      row width="100%"
        button id="b1" press=doScrollBy aria-keyshortcuts="d" testId="b1"
          text "Down"
        button id="b2" press=doScrollBy testId="b2"
          text "View"
        button id="b3" press=doFocus aria-keyshortcuts="f" testId="b3"
          text `scrolled=${{scrollCount}}`
      scroll id="scroller" scroll=onScroll height="4lh" width="100%"
{items}"#
    );
    let mut host =
        Host::boot(compile_terminal(&src), "/", (), (), Mode::Fullscreen, 60, 8).unwrap();
    let _ = host.frame();

    // Pure scrollBy command must bump generation.
    let g0 = host.generation;
    host.handle_key(Key::Char('d')).unwrap();
    assert!(host.generation > g0, "pure scrollBy must bump generation");
    let _ = host.frame();

    // Pure scrollIntoView command (via keydown handler) must bump generation.
    let g1 = host.generation;
    host.handle_key(Key::Char('v')).unwrap();
    assert!(
        host.generation > g1,
        "pure scrollIntoView must bump generation"
    );
    let _ = host.frame();

    // Pure focus command must bump generation.
    let b2 = host.find_by_id("b2").unwrap();
    let g2 = host.generation;
    host.handle_key(Key::Char('f')).unwrap();
    assert_eq!(host.focused(), Some(b2));
    assert!(host.generation > g2, "pure focus must bump generation");
    let _ = host.frame();

    // End/Home and MouseWheel must post Event::Scroll to CoreEngine (recorded in engine turns).
    use exact_engine_api::{Cause, Engine, Event};
    let before_home = host.engine().next_turn_index();
    host.handle_key(Key::Named("Home")).unwrap();
    let home_turns = host.engine().turns(before_home);
    assert!(
        home_turns
            .iter()
            .any(|t| matches!(t.cause, Cause::Event(Event::Scroll { .. }))),
        "Home must post Event::Scroll, got turns: {home_turns:?}"
    );
    let _ = host.frame();

    let before_end = host.engine().next_turn_index();
    host.handle_key(Key::Named("End")).unwrap();
    let end_turns = host.engine().turns(before_end);
    assert!(
        end_turns
            .iter()
            .any(|t| matches!(t.cause, Cause::Event(Event::Scroll { .. }))),
        "End must post Event::Scroll, got turns: {end_turns:?}"
    );
    let _ = host.frame();

    let before_wheel = host.engine().next_turn_index();
    host.handle_mouse(MouseEvent {
        col: 2,
        row: 2,
        kind: MouseKind::WheelUp,
    })
    .unwrap();
    let wheel_turns = host.engine().turns(before_wheel);
    assert!(
        wheel_turns
            .iter()
            .any(|t| matches!(t.cause, Cause::Event(Event::Scroll { .. }))),
        "WheelUp must post Event::Scroll, got turns: {wheel_turns:?}"
    );
}

#[test]
fn nested_scroll_into_view_accounts_for_inner_scroll_offset_and_crlf_textarea_moves_lines() {
    let inner_rows: String = (1..=10)
        .map(|i| format!("          button id=\"inner-{i}\" testId=\"inner-{i}\"\n            text \"Inner {i}\"\n"))
        .collect();
    let src = format!(
        r#"
component App
  action onKey(k: string)
    if k == "r"
      scrollIntoView("inner-9", block="end")
  view
    column keydown=onKey width="100%" height="100%"
      button id="go"
        text "Reveal"
      scroll id="outer" height="5lh" width="100%"
        text "Header 1"
        text "Header 2"
        scroll id="inner" height="3lh" width="100%"
{inner_rows}        text "Footer"
"#
    );
    let mut host =
        Host::boot(compile_terminal(&src), "/", (), (), Mode::Fullscreen, 40, 8).unwrap();
    let _ = host.frame();
    host.handle_key(Key::Char('r')).unwrap();
    let screen = host.frame().grid.text();
    assert!(
        screen.contains("Inner 9"),
        "target inside nested scrollers must be revealed in viewport:\n{screen}"
    );
    // Outer scroller must NOT be overscrolled past the inner container onto only Footer.
    assert!(
        screen.contains("Header 1") && screen.contains("Header 2"),
        "outer scroller must not overscroll when scrolled inner already puts Inner 9 in outer viewport:\n{screen}"
    );

    // CRLF textarea movement (Home, ArrowUp, ArrowDown, End).
    let ta_src = r#"
component App
  state body = "abc\u{000d}\ndefg\u{000d}\nhi"
  action setBody(v: string)
    body = v
  view
    column width="100%" height="100%"
      textarea id="ta" value=body input=setBody aria-label="Body" height="4lh" width="20ch"
"#;
    let mut ta_host = Host::boot(
        compile_terminal(ta_src),
        "/",
        (),
        (),
        Mode::Fullscreen,
        30,
        6,
    )
    .unwrap();
    let _ = ta_host.frame();
    // Caret starts at end of "hi" (line 2, col 2). ArrowUp lands on line 1 col 2 (between 'e' and 'f').
    ta_host.handle_key(Key::Named("ArrowUp")).unwrap();
    ta_host.handle_key(Key::Char('X')).unwrap();
    let _ = ta_host.frame();
    let ta = ta_host.find_by_id("ta").unwrap();
    assert_eq!(
        ta_host
            .companion()
            .nodes
            .get(&ta)
            .and_then(|m| m.value.as_deref()),
        Some("abc\r\ndeXfg\r\nhi")
    );
    // Home moves to start of current CRLF line (before 'd'), typing 'Y' inserts there.
    ta_host.handle_key(Key::Named("Home")).unwrap();
    ta_host.handle_key(Key::Char('Y')).unwrap();
    let _ = ta_host.frame();
    assert_eq!(
        ta_host
            .companion()
            .nodes
            .get(&ta)
            .and_then(|m| m.value.as_deref()),
        Some("abc\r\nYdeXfg\r\nhi")
    );
}

struct LiveReloadCalls {
    live_frames: HashMap<String, Decoded>,
    cancelled: Vec<Ticket>,
    seen_modes: Vec<String>,
}

impl CallHandler for LiveReloadCalls {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        if source == "mode_probe" {
            let mode = args.first().and_then(Value::as_str).unwrap_or("");
            self.seen_modes.push(mode.to_string());
            return Ok(Value::str(mode));
        }
        Err(format!("unexpected call {source}"))
    }

    fn live_image(&mut self, src: &str) -> Option<Decoded> {
        self.live_frames.get(src).cloned()
    }

    fn on_cancelled(&mut self, tickets: &[Ticket]) {
        self.cancelled.extend_from_slice(tickets);
    }
}

#[test]
fn hot_reload_preserves_live_images_resets_cursor_override_and_boots_inline_mode() {
    let src = r#"
type Terminal = {
  mode: string,
  images: string,
  colors: number,
  log: number,
  printed: string,
  seq: number,
}
component App
  resource term = exactSurface("terminal") as shape Terminal
  resource m = mode_probe(term.mode, term.seq) as shape string
  view
    column width="100%" height="6lh"
      text m
      image "live://cam" width="4ch" height="2lh" id="img"
"#;
    let mut live_frames = HashMap::new();
    live_frames.insert(
        "live://cam".to_string(),
        Decoded {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255,
            ],
            png: Vec::new(),
        },
    );
    let calls = LiveReloadCalls {
        live_frames,
        cancelled: Vec::new(),
        seen_modes: Vec::new(),
    };
    let mut host = Host::boot(compile_terminal(src), "/", calls, (), Mode::Inline, 40, 10).unwrap();
    let _ = host.frame();
    let img = host.find_by_id("img").unwrap();
    assert!(host.images.get(img).is_some(), "live image loaded on boot");

    // commit_staged_reload must preserve live:// image.
    host.reload_plan_with_carry(compile_terminal(src)).unwrap();
    let img2 = host.find_by_id("img").unwrap();
    assert!(
        host.images.get(img2).is_some(),
        "live:// image must survive commit_staged_reload"
    );

    // reload_plan must clear cursor_override and boot with inline mode (never fullscreen).
    host.cursor_override = Some((5, 5));
    host.reload_plan(compile_terminal(src), "/").unwrap();
    assert_eq!(host.cursor_override, None);
    assert!(
        host.calls().seen_modes.iter().all(|m| m == "inline"),
        "reload_plan must not issue fullscreen probe in inline mode: {:?}",
        host.calls().seen_modes
    );

    // Inline pending ESC[6n] queries stay bounded even while a modal stays open across many frames.
    let modal_src = r#"
component App
  state tick = 0
  action open
    showModal("m")
  action bump
    tick = tick + 1
  view
    column width="100%" height="auto"
      button id="o" press=open aria-keyshortcuts="o"
        text `tick=${tick}`
      dialog id="m" width="20ch" height="4lh"
        button id="b" press=bump aria-keyshortcuts="b"
          text "Bump"
"#;
    let mut mhost = Host::boot(
        compile_terminal(modal_src),
        "/",
        (),
        (),
        Mode::Inline,
        40,
        10,
    )
    .unwrap();
    let mut vt = Vt::new(&mhost);
    vt.render(&mut mhost);
    mhost.handle_key(Key::Char('o')).unwrap();
    let mut inline = Inline::new(mhost.image_protocol);
    for _ in 0..40 {
        mhost.generation = mhost.generation.wrapping_add(1);
        let mut out = String::new();
        let _ = inline.frame(&mhost, &mut out);
    }
    assert!(
        inline.unanswered() <= 16,
        "Inline::queries grew unbounded: {}",
        inline.unanswered()
    );
}

fn editor(kind: &str, value: &str) -> Host {
    let src = format!(
        r#"
component App
  state body = "{value}"
  action setBody(v: string)
    body = v
  view
    column width="100%" height="100%"
      {kind} id="edit" value=body input=setBody aria-label="Body" height="2lh" width="5ch"
      button id="save"
        text "Save"
"#
    );
    let mut host =
        Host::boot(compile_terminal(&src), "/", (), (), Mode::Fullscreen, 20, 6).unwrap();
    host.frame();
    assert_eq!(host.focused(), Some(host.find_by_id("edit").unwrap()));
    host
}

fn assert_body(host: &mut Host, expected: &str) {
    host.frame();
    let node = host.find_by_id("edit").unwrap();
    assert_eq!(
        host.companion().nodes[&node].value.as_deref(),
        Some(expected)
    );
}

#[test]
fn textarea_moves_by_wrapped_rows_and_terminal_columns_without_leaving_the_field() {
    let mut host = editor("textarea", "界abcde");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    assert_eq!(vt.cursor(), (1, 2));
    host.handle_key(Key::Named("ArrowUp")).unwrap();
    vt.render(&mut host);
    assert_eq!(vt.cursor(), (0, 2));
    host.handle_key(Key::Named("ArrowUp")).unwrap();
    host.handle_key(Key::Char('!')).unwrap();
    assert_body(&mut host, "界!abcde");
    host.handle_key(Key::Named("ArrowDown")).unwrap();
    host.handle_key(Key::Named("ArrowDown")).unwrap();
    host.handle_key(Key::Char('?')).unwrap();
    assert_body(&mut host, "界!abcde?");
}

#[test]
fn mouse_targets_presented_rows_after_vertical_and_horizontal_scrolling() {
    let mut host = editor("textarea", "abcde界xyzt");
    let click = MouseEvent {
        col: 1,
        row: 0,
        kind: MouseKind::Down,
    };
    // The continuation of the wide glyph on the first visible row belongs to that glyph.
    assert_eq!(host.frame().grid.cell(0, 0).text, "界");
    host.handle_mouse(click).unwrap();
    host.handle_key(Key::Char('!')).unwrap();
    assert_body(&mut host, "abcde!界xyzt");

    let mut host = editor("input", "abcdefgh");
    assert_eq!(host.frame().grid.cell(0, 0).text, "e");
    // Home has not been presented. Hit-test what was actually flushed.
    host.handle_key(Key::Named("Home")).unwrap();
    host.handle_mouse(click).unwrap();
    host.handle_key(Key::Char('!')).unwrap();
    assert_body(&mut host, "abcde!fgh");
}

#[test]
fn extending_a_grapheme_in_the_middle_keeps_the_next_edit_before_the_suffix() {
    let mut host = editor("input", "az");
    host.handle_key(Key::Named("ArrowLeft")).unwrap();
    host.handle_key(Key::Char('\u{301}')).unwrap();
    host.frame();
    host.handle_key(Key::Char('!')).unwrap();
    assert_body(&mut host, "a\u{301}!z");
    host.handle_paste("\u{fe0f}").unwrap();
    host.frame();
    host.handle_key(Key::Named("Backspace")).unwrap();
    assert_body(&mut host, "a\u{301}z");
}

#[test]
fn split_bracketed_paste_treats_crlf_as_one_line_break() {
    let mut decoder = exact_terminal::Decoder::new();
    assert!(decoder.feed(b"\x1b[200~abc\r").is_empty());
    let events = decoder.feed(b"\ndef\x1b[201~");
    let [exact_terminal::TermInput::Paste(paste)] = events.as_slice() else {
        panic!("expected one paste, got {events:?}");
    };
    for (kind, expected) in [("textarea", "abc\ndef"), ("input", "abc def")] {
        let mut host = editor(kind, "");
        host.handle_paste(paste).unwrap();
        assert_body(&mut host, expected);
    }
}

#[test]
fn mouse_maps_the_password_mask_and_empty_hard_lines() {
    let click = MouseEvent {
        col: 1,
        row: 0,
        kind: MouseKind::Down,
    };
    let mut host = editor(r#"input type="password""#, "界abc");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);
    let screen = vt.text(false);
    assert!(screen.contains("••••") && !screen.contains("界"));
    host.handle_mouse(click).unwrap();
    host.handle_key(Key::Named("Delete")).unwrap();
    assert_body(&mut host, "界bc");

    let mut host = editor("textarea", r"a\n\nb");
    host.handle_mouse(click).unwrap();
    host.handle_key(Key::Char('!')).unwrap();
    assert_body(&mut host, "a\n!\nb");
}
