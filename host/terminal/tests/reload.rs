//! W1/W10 verification tests for Slice 1 of LLP 1211.003:
//! Atomic Contract `Plan` live reload, field-name-aware `types_compatible`, initializer-aware
//! state carry, `SurfaceStore` rebind, and `Mode::Inline` scrollback preservation.

use exact_plan::{Plan, Value};
use exact_terminal::inline::Inline;
use exact_terminal::keys::Key;
use exact_terminal::reload::{render_overlay_grid, OverlayTone};
use exact_terminal::{
    CallHandler, Host, Mode, PixelFormat, PixelFrame, RasterMode, ScaleFit, SurfaceFrame,
    SurfaceStore,
};
use std::sync::Arc;

fn compile_terminal(src: &str) -> Plan {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact-term-reload-test-{}-{seq}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("terminal.contract");
    std::fs::write(&path, src).unwrap();
    let plan = contract::compile_path_terminal(&path).expect("compile terminal contract");
    let _ = std::fs::remove_dir_all(&dir);
    plan
}

#[test]
fn mutated_slot_carried_untouched_initializer_updated_and_caret_preserved() {
    let v1 = r#"
type Cmd = {
  name: string,
  help: string,
}

component App:
  state draft = ""
  state commands = [
    Cmd(name="/help", help="show help"),
  ]

  action writeDraft(v: string):
    draft = v

  view:
    column width="100%" height="100%":
      text `cmds: ${commands.length}` testId="cmd-count"
      input id="prompt" value=draft input=writeDraft aria-label="Prompt" testId="prompt"
"#;

    let v2 = r#"
type Cmd = {
  name: string,
  help: string,
}

component App:
  state draft = ""
  state commands = [
    Cmd(name="/help", help="show help"),
    Cmd(name="/reload", help="live reload"),
  ]

  action writeDraft(v: string):
    draft = v

  view:
    column width="100%" height="100%":
      text "HEADER V2" testId="hdr"
      text `cmds: ${commands.length}` testId="cmd-count"
      input id="prompt" value=draft input=writeDraft aria-label="Prompt" testId="prompt"
"#;

    let mut host = Host::boot(compile_terminal(v1), "/", (), (), Mode::Fullscreen, 60, 12).unwrap();
    let _ = host.frame();
    // Focus prompt, type "hello", move caret left by 2 (between "hel" and "lo").
    let prompt = host.find_by_id("prompt").expect("prompt");
    assert_eq!(host.focused(), Some(prompt));
    for ch in ['h', 'e', 'l', 'l', 'o'] {
        host.handle_key(Key::Char(ch)).unwrap();
    }
    host.handle_key(Key::Named("ArrowLeft")).unwrap();
    host.handle_key(Key::Named("ArrowLeft")).unwrap();
    let before = host.frame().grid.text();
    assert!(before.contains("cmds: 1"), "v1 screen:\n{before}");
    assert!(before.contains("hello"), "v1 screen:\n{before}");

    // Reload to v2: mutated `draft` must carry, untouched `commands` must update to len 2,
    // and mid-line caret must stay at offset 3 so typing 'X' yields "helXlo".
    let report = host.reload_plan_with_carry(compile_terminal(v2)).unwrap();
    assert!(
        report.carried_slots.iter().any(|s| s == "draft"),
        "expected draft carried: {report:?}"
    );
    assert!(
        !report.carried_slots.iter().any(|s| s == "commands"),
        "untouched commands should pick up edited initializer: {report:?}"
    );
    assert!(
        report.reset_slots.is_empty(),
        "unexpected resets: {report:?}"
    );

    host.handle_key(Key::Char('X')).unwrap();
    let after = host.frame().grid.text();
    assert!(after.contains("HEADER V2"), "v2 screen:\n{after}");
    assert!(after.contains("cmds: 2"), "v2 screen:\n{after}");
    assert!(
        after.contains("helXlo"),
        "mid-line caret not preserved:\n{after}"
    );
}

#[test]
fn swapped_record_field_names_are_rejected_and_reset_loudly() {
    let v1 = r#"
type Pair = {
  first: string,
  second: string,
}

component App:
  state item = Pair(first="A", second="B")

  action mutate:
    item = Pair(first="MUTATED_FIRST", second="MUTATED_SECOND")

  view:
    column width="100%" height="100%":
      button id="go" press=mutate:
        text `${item.first}:${item.second}`
"#;

    // Same arity and types (string, string), but field names swapped!
    // Positional Value::conforms alone would silently transpose fields; types_compatible must reset.
    let v2 = r#"
type Pair = {
  second: string,
  first: string,
}

component App:
  state item = Pair(second="NEW_S", first="NEW_F")

  action mutate:
    item = Pair(second="X", first="Y")

  view:
    column width="100%" height="100%":
      button id="go" press=mutate:
        text `${item.first}:${item.second}`
"#;

    let mut host = Host::boot(compile_terminal(v1), "/", (), (), Mode::Fullscreen, 50, 8).unwrap();
    let _ = host.frame();
    let btn = host.find_by_id("go").unwrap();
    host.press_node(btn).unwrap();
    assert!(host
        .frame()
        .grid
        .text()
        .contains("MUTATED_FIRST:MUTATED_SECOND"));

    let report = host.reload_plan_with_carry(compile_terminal(v2)).unwrap();
    assert!(
        report.reset_slots.iter().any(|s| s == "item"),
        "swapped record fields must reset loudly: {report:?}"
    );
    let after = host.frame().grid.text();
    assert!(
        after.contains("NEW_F:NEW_S"),
        "expected clean re-init after field swap:\n{after}"
    );
}

struct SurfaceCalls {
    store: Arc<SurfaceStore>,
}

impl CallHandler for SurfaceCalls {
    fn call(&mut self, source: &str, _args: &[Value]) -> Result<Value, String> {
        Err(format!("unexpected call {source}"))
    }
    fn surfaces(&self) -> Option<&SurfaceStore> {
        Some(&self.store)
    }
}

#[test]
fn surface_store_frame_and_mount_gen_survive_contract_reload() {
    let v1 = r#"
component App
  state n = 0
  view
    column width="100%" height="100%"
      column id="pane" width="100%" height="6lh"
        text ""
"#;
    // Inserting an extra header shifts `pane`'s scene u32 node ID!
    let v2 = r#"
component App
  state n = 0
  view
    column width="100%" height="100%"
      text "Inserted Header"
      column id="pane" width="100%" height="6lh"
        text ""
"#;

    let store = Arc::new(SurfaceStore::new());
    let mut host = Host::boot(
        compile_terminal(v1),
        "/",
        SurfaceCalls {
            store: store.clone(),
        },
        (),
        Mode::Fullscreen,
        40,
        10,
    )
    .unwrap();
    let _ = store.register("pane");
    host.sync_surface_layout();
    let g1 = store.geometry("pane");
    assert!(g1.visible);
    let orig_mount = g1.mount_gen;

    let frame = PixelFrame::new(
        4,
        4,
        PixelFormat::Rgb24,
        RasterMode::HalfBlock,
        ScaleFit::Stretch,
        Arc::from(vec![200u8; 4 * 4 * 3]),
    )
    .unwrap();
    store.present("pane", SurfaceFrame::Pixels(frame), Some(orig_mount));
    assert!(store.get_frame("pane").is_some());

    host.reload_plan_with_carry(compile_terminal(v2)).unwrap();
    let g2 = store.geometry("pane");
    assert_eq!(
        g2.mount_gen, orig_mount,
        "mount_gen must stay stable across live reload"
    );
    assert!(
        store.get_frame("pane").is_some(),
        "retained surface frame must not be wiped on live reload"
    );
}

struct InlineHarnessCalls {
    seen_modes: Vec<String>,
    entries: Vec<(String, String, bool)>,
    emit_empty_once: bool,
    approval_active: bool,
}

impl CallHandler for InlineHarnessCalls {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        if source != "feed" {
            return Err(format!("unknown source {source}"));
        }
        let mode = args.first().and_then(|v| v.as_str()).unwrap_or("");
        let printed = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
        self.seen_modes.push(mode.to_string());

        let list = if self.emit_empty_once {
            self.emit_empty_once = false;
            Vec::new()
        } else {
            let skip = if printed.is_empty() {
                0
            } else {
                self.entries
                    .iter()
                    .position(|(id, _, _)| id == printed)
                    .map_or(0, |i| i + 1)
            };
            self.entries[skip..]
                .iter()
                .map(|(id, body, busy)| {
                    Value::record(vec![Value::str(id), Value::str(body), Value::Bool(*busy)])
                })
                .collect()
        };
        Ok(Value::record(vec![
            Value::list(list),
            Value::Bool(self.approval_active),
        ]))
    }
}

fn inline_contract(footer_label: &str, include_approval: bool) -> String {
    let approval = if include_approval {
        r#"
        if data.approval
          button id="approve-btn" press=noop aria-keyshortcuts="1" testId="approve"
            text "1. Approve Tool"
"#
    } else {
        ""
    };
    format!(
        r#"
type Terminal = {{
  mode: string,
  images: string,
  colors: number,
  log: number,
  printed: string,
  seq: number,
}}

type Entry = {{
  id: string,
  body: string,
  busy: bool,
}}

type Feed = {{
  entries: Entry[],
  approval: bool,
}}

component App
  resource terminal = exactSurface("terminal") as shape Terminal
  resource data = feed(terminal.mode, terminal.printed, terminal.seq) as shape Feed
  state dummy = 0

  action noop
    dummy = dummy + 1

  view
    column width="100%" height="auto"
      column role="log" testId="log" width="100%"
        for e in data.entries key=e.id
          column id=e.id aria-busy=e.busy width="100%"
            text e.body
      column testId="live" width="100%"
{approval}
        text "{footer_label}" testId="footer"
"#
    )
}

#[test]
fn inline_reload_preserves_scrollback_no_spurious_fullscreen_call_and_arms_new_button_post_flush() {
    let calls = InlineHarnessCalls {
        seen_modes: Vec::new(),
        entries: vec![
            ("e1".into(), "SETTLED_LINE_ONE".into(), false),
            ("e2".into(), "SETTLED_LINE_TWO".into(), false),
            ("e3".into(), "LIVE_STREAMING".into(), true),
        ],
        emit_empty_once: false,
        approval_active: false,
    };
    let mut host = Host::boot(
        compile_terminal(&inline_contract("FOOTER_V1", false)),
        "/",
        calls,
        (),
        Mode::Inline,
        60,
        14,
    )
    .unwrap();
    // B2 check: never issued a bogus "fullscreen" boot call!
    assert!(
        host.calls().seen_modes.iter().all(|m| m == "inline"),
        "spurious non-inline call on boot: {:?}",
        host.calls().seen_modes
    );

    let mut inline = Inline::new(host.image_protocol);
    let mut parser = vt100::Parser::new(14.try_into().unwrap(), 60.try_into().unwrap(), 200);
    let read_all = |p: &mut vt100::Parser| -> String {
        let mut lines = Vec::new();
        let max_scroll = {
            p.screen_mut().set_scrollback(usize::MAX);
            let s = p.screen().scrollback();
            p.screen_mut().set_scrollback(0);
            s
        };
        if max_scroll > 0 {
            p.screen_mut().set_scrollback(max_scroll);
            for r in 0..max_scroll.min(200) {
                lines.push(p.screen().contents_between(r as u16, 0, r as u16, 60));
            }
            p.screen_mut().set_scrollback(0);
        }
        lines.push(p.screen().contents());
        lines.join("\n")
    };
    let mut out = String::new();
    if let Some((staged, surf)) = inline.frame(&host, &mut out) {
        parser.process(out.as_bytes());
        host.commit_presented(staged);
        if let Some((log, printed)) = surf {
            host.sync_surface_printed(log, printed).unwrap();
        }
    }
    let before_all = read_all(&mut parser);
    assert!(
        before_all.contains("SETTLED_LINE_ONE"),
        "before:\n{before_all}"
    );
    assert!(
        before_all.contains("SETTLED_LINE_TWO"),
        "before:\n{before_all}"
    );
    assert!(before_all.contains("FOOTER_V1"), "before:\n{before_all}");

    // Seed transient empty frame + reload Contract with new approval button + new footer!
    host.calls_mut().approval_active = true;
    let report = host
        .reload_plan_with_carry(compile_terminal(&inline_contract("FOOTER_V2", true)))
        .unwrap();
    assert!(
        host.calls().seen_modes.iter().all(|m| m == "inline"),
        "spurious non-inline call on reload: {:?}",
        host.calls().seen_modes
    );
    assert!(report.carried_resources >= 1, "expected carried resource");

    // Newly added approval button must NOT be armed before post-flush commit!
    let approve_nid = host.find_by_id("approve-btn").expect("approve-btn");
    assert!(
        !host.is_armed(approve_nid),
        "newly introduced approval button must stay unarmed until flush"
    );

    // Rebind inline writer and render with bottom-composited host overlay!
    inline.rebind_after_reload(&host);
    let ov = render_overlay_grid(60, OverlayTone::Info, "reloaded gen #1", &[], 2);
    let mut out2 = String::new();
    if let Some((staged, surf)) = inline.frame_with_overlay(&host, ov.as_ref(), 1, &mut out2) {
        assert!(
            !out2.contains("\x1b[2J"),
            "inline reload must never clear terminal scrollback: {out2:?}"
        );
        parser.process(out2.as_bytes());
        host.commit_presented(staged);
        if let Some((log, printed)) = surf {
            host.sync_surface_printed(log, printed).unwrap();
        }
    }
    assert!(
        host.is_armed(approve_nid),
        "approval button must arm after flush"
    );
    let full = read_all(&mut parser);
    assert_eq!(
        full.matches("SETTLED_LINE_ONE").count(),
        1,
        "settled entry must not be reprinted:\n{full}"
    );
    assert_eq!(
        full.matches("SETTLED_LINE_TWO").count(),
        1,
        "settled entry must not be reprinted:\n{full}"
    );
    assert!(
        full.contains("FOOTER_V2"),
        "reloaded footer missing:\n{full}"
    );
    assert!(
        full.contains("reloaded gen #1"),
        "bottom overlay missing:\n{full}"
    );
}

#[test]
fn counted_work_inline_reload_reprints_zero_settled_rows_at_10_100_800() {
    for count in [10usize, 100, 800] {
        let mut entries: Vec<(String, String, bool)> = (0..count)
            .map(|i| (format!("e{i}"), format!("ROW_TOKEN_{i}"), false))
            .collect();
        entries.push(("live".into(), "LIVE_TAIL".into(), true));
        let calls = InlineHarnessCalls {
            seen_modes: Vec::new(),
            entries,
            emit_empty_once: false,
            approval_active: false,
        };
        let mut host = Host::boot(
            compile_terminal(&inline_contract("F1", false)),
            "/",
            calls,
            (),
            Mode::Inline,
            80,
            24,
        )
        .unwrap();
        let mut inline = Inline::new(host.image_protocol);
        let mut out = String::new();
        if let Some((staged, surf)) = inline.frame(&host, &mut out) {
            host.commit_presented(staged);
            if let Some((log, printed)) = surf {
                host.sync_surface_printed(log, printed).unwrap();
            }
        }

        // Reload and verify 0 settled rows are emitted into the diff output!
        host.reload_plan_with_carry(compile_terminal(&inline_contract("F2", false)))
            .unwrap();
        inline.rebind_after_reload(&host);
        let mut out_reload = String::new();
        let _ = inline.frame(&host, &mut out_reload);
        assert!(
            !out_reload.contains("ROW_TOKEN_"),
            "count={count}: inline reload reprinted settled row(s)!"
        );
        assert!(out_reload.contains("F2"));
    }
}
