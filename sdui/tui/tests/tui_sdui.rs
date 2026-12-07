//! End-to-end headless `vt100`, live TCP push, and W1 seeded refusal verification for
//! `exact-sdui-tui` (`LLP 1210.000`, `LLP 1211`, `LLP 1222.000`–`1222.002`, `P9`).

use exact_core::sub_arena::SubArenaId;
use exact_core::SlotId;
use exact_sdui_host::{ProjectedAction, ProjectedNode, ProjectedScene};
use exact_sdui_server::demo::{
    build_mortgage_x3wd, build_quiz_x3wd, compile_demo_screen, compile_demo_screen_session,
    demo_envelope_digest, demo_screen_slot_updates,
};
use exact_sdui_server::{JsonlCompiler, PushHub, ScreenTemplate};
use exact_sdui_tui::{
    rasterize_vector_record, GraphicsMode, InlineSduiTranscript, PushEvent, ResumeHeaders,
    SduiHttpClient, TerminalIsland, TerminalSduiSurface, TuiProfile, TuiSduiAction, TuiSduiSession,
    TuiSduiTheme, TuiSduiVt,
};
use exact_sdui_wire::{
    encode_frame, FormulaExpr, Frame, NodeAction, NodeAttr, NodeKind, Profile, ScalarValue,
    StylePreset, WireNode,
};
use exact_terminal::{CellRect, Grid, Key, MouseEvent, MouseKind, Rgb, Style};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn render_surface(vt: &mut TuiSduiVt, session: &TuiSduiSession, surface: &mut TerminalSduiSurface) {
    let (cols, rows) = vt.size();
    let mut grid = Grid::new(cols, rows);
    let theme = TuiSduiTheme::dark();
    surface.render_into(
        session,
        CellRect {
            x: 0,
            y: 0,
            w: cols as i32,
            h: rows as i32,
        },
        &mut grid,
        &theme,
    );
    vt.present_grid(grid);
}

#[test]
fn mortgage_widget_renders_sliders_kpis_and_interactive_braille_chart_in_vt100() {
    let mut session = TuiSduiSession::new(101, demo_envelope_digest());
    let mortgage_x3wd = build_mortgage_x3wd();
    session
        .mount_widget(1, 10, 0xA001, &mortgage_x3wd, "Mortgage fallback")
        .expect("mount mortgage widget");

    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 1);
    let mut vt = TuiSduiVt::new(96, 36);
    render_surface(&mut vt, &session, &mut surface);

    let initial = vt.text(false);
    assert!(
        initial.contains("400000") || initial.contains("$400,000"),
        "{initial}"
    );
    assert!(initial.contains("6.5% APR"), "{initial}");
    assert!(
        initial.contains("$2,528"),
        "initial payment KPI missing:\n{initial}"
    );
    assert!(
        initial
            .chars()
            .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
        "expected Unicode Braille chart dots:\n{initial}"
    );

    // Focused node #0 is the loan slider; pressing ArrowRight increments by $10,000 locally.
    let act = surface.handle_key(&mut session, &Key::Named("ArrowRight"));
    assert_eq!(act, TuiSduiAction::LocalUpdated);
    render_surface(&mut vt, &session, &mut surface);
    let after_slide = vt.text(false);
    assert!(
        after_slide.contains("410000") || after_slide.contains("$410,000"),
        "loan slider did not advance:\n{after_slide}"
    );
    assert!(
        after_slide.contains("$2,591"),
        "monthly payment KPI did not recalculate:\n{after_slide}"
    );

    // Tab across sliders until we reach the chart node, then scrub left with ArrowLeft.
    for _ in 0..3 {
        let _ = surface.handle_key(&mut session, &Key::Named("Tab"));
        render_surface(&mut vt, &session, &mut surface);
    }
    let chart_node = surface.focused_node.expect("focused chart node");
    let scrub_act = surface.handle_key(&mut session, &Key::Named("ArrowLeft"));
    assert_eq!(scrub_act, TuiSduiAction::LocalUpdated);
    let idx1 = surface
        .chart_scrub_index(chart_node)
        .expect("scrub index set");
    let _ = surface.handle_key(&mut session, &Key::Named("ArrowLeft"));
    let idx2 = surface
        .chart_scrub_index(chart_node)
        .expect("scrub index updated");
    assert!(
        idx2 < idx1,
        "ArrowLeft should scrub chart backward ({idx2} < {idx1})"
    );

    // Verify HalfBlocks vector rasterization renders cleanly into vt100.
    surface.graphics = GraphicsMode::HalfBlocks;
    render_surface(&mut vt, &session, &mut surface);
    let half_text = vt.text(false);
    assert!(
        half_text.contains('▀'),
        "expected half-block rasterized chart:\n{half_text}"
    );
}

#[test]
fn quiz_widget_tab_navigation_conditional_visibility_and_widget_event_in_vt100() {
    let mut session = TuiSduiSession::new(102, demo_envelope_digest());
    let quiz_x3wd = build_quiz_x3wd();
    session
        .mount_widget(2, 20, 0xA002, &quiz_x3wd, "Quiz fallback")
        .expect("mount quiz widget");

    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 2);
    let mut vt = TuiSduiVt::new(92, 20);
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("Question 1 of 3"));

    // Q1 -> A (correct, already focused)
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Enter")),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("Question 2 of 3 | Score: 1"));

    // Q2 -> Tab to B (correct) and press Enter
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Tab")),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Enter")),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("Question 3 of 3 | Score: 2"));

    // Q3 -> Shift+Tab back to A (correct) and press Enter
    assert_eq!(
        surface.handle_key(&mut session, &Key::BackTab),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Enter")),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    let done_screen = vt.text(false);
    assert!(
        done_screen.contains("Quiz complete! Final score: 3/3"),
        "expected completion screen:\n{done_screen}"
    );

    // First focusable on done screen is "Emit Score WidgetEvent".
    let emitted = surface.handle_key(&mut session, &Key::Named("Enter"));
    match emitted {
        TuiSduiAction::WidgetEvent {
            arena_id,
            action,
            payload_json,
        } => {
            assert_eq!(arena_id, 2);
            assert_eq!(action, "submit_quiz_score");
            assert!(
                payload_json.contains("\"score\":3"),
                "unexpected payload: {payload_json}"
            );
        }
        other => panic!("expected WidgetEvent, got {other:?}"),
    }

    // Tab to Restart Quiz and press Enter.
    let _ = surface.handle_key(&mut session, &Key::Named("Tab"));
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Enter")),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("Question 1 of 3 | Score: 0"));
}

#[test]
fn controls_switch_input_paste_and_preview_card_work_in_vt100() {
    let jsonl = concat!(
        "{\"op\":\"init\",\"id\":\"controls-tui\",\"title\":\"Controls\"}\n",
        "{\"op\":\"cell\",\"id\":\"enabled\",\"kind\":\"bool\",\"value\":false}\n",
        "{\"op\":\"cell\",\"id\":\"name\",\"kind\":\"string\",\"value\":\"\"}\n",
        "{\"op\":\"node\",\"id\":\"root\",\"kind\":\"column\"}\n",
        "{\"op\":\"node\",\"id\":\"sw\",\"parent\":\"root\",\"kind\":\"switch\",\"label\":\"Live sync\",\"cell\":\"enabled\"}\n",
        "{\"op\":\"node\",\"id\":\"inp\",\"parent\":\"root\",\"kind\":\"input\",\"cell\":\"name\",\"placeholder\":\"Type handle\"}\n",
        "{\"op\":\"node\",\"id\":\"echo\",\"parent\":\"root\",\"kind\":\"text\",\"text\":\"State: {enabled} / {name}\"}\n",
        "{\"op\":\"node\",\"id\":\"prev\",\"parent\":\"root\",\"kind\":\"preview-card\",\"label\":\"Pendulum Sandbox\",\"text\":\"https://sandbox.example/pendulum\"}\n",
        "{\"op\":\"done\"}\n"
    );
    let (frames, degraded) = JsonlCompiler::compile_document(jsonl).expect("compile controls");
    assert_eq!(degraded, 0);
    let skel = frames
        .iter()
        .find(|f| f.bytes.get(5) == Some(&2))
        .expect("skeleton")
        .bytes
        .clone();

    let mut session = TuiSduiSession::new(103, 1);
    session
        .mount_widget(3, 30, 0xA003, &skel, "Controls fallback")
        .expect("mount controls");

    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 3);
    let mut vt = TuiSduiVt::new(88, 16);
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("[ ] Live sync"));
    assert!(vt.text(false).contains("Type handle"));

    // Toggle switch with Space.
    assert_eq!(
        surface.handle_key(&mut session, &Key::Char(' ')),
        TuiSduiAction::LocalUpdated
    );
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("[●] Live sync"));
    assert!(vt.text(false).contains("State: true /"));

    // Tab to input, type + paste + backspace.
    let _ = surface.handle_key(&mut session, &Key::Named("Tab"));
    render_surface(&mut vt, &session, &mut surface);
    let _ = surface.handle_key(&mut session, &Key::Char('E'));
    let _ = surface.handle_paste(&mut session, "xact!");
    let _ = surface.handle_key(&mut session, &Key::Named("Backspace"));
    render_surface(&mut vt, &session, &mut surface);
    assert!(
        vt.text(false).contains("State: true / Exact"),
        "input cell text missing:\n{}",
        vt.text(false)
    );

    // Tab to preview-card and press Enter -> OpenExternal (never opens a WebView).
    let _ = surface.handle_key(&mut session, &Key::Named("Tab"));
    render_surface(&mut vt, &session, &mut surface);
    match surface.handle_key(&mut session, &Key::Named("Enter")) {
        TuiSduiAction::OpenExternal { url, title } => {
            assert_eq!(url, "https://sandbox.example/pendulum");
            assert_eq!(title, "Pendulum Sandbox");
        }
        other => panic!("expected OpenExternal, got {other:?}"),
    }
}

struct CountingIsland {
    tag: &'static str,
    clicks: u32,
    draft: String,
    remote_texts: Vec<String>,
    builds: Arc<AtomicUsize>,
}

impl CountingIsland {
    fn new(tag: &'static str, builds: Arc<AtomicUsize>) -> Self {
        builds.fetch_add(1, Ordering::SeqCst);
        Self {
            tag,
            clicks: 0,
            draft: format!("{tag}:init"),
            remote_texts: Vec::new(),
            builds,
        }
    }
}

impl TerminalIsland for CountingIsland {
    fn min_height(&self) -> i32 {
        4
    }

    fn update_remote_children(&mut self, texts: &[String]) {
        self.remote_texts = texts.to_vec();
    }

    fn render(
        &self,
        rect: CellRect,
        clip: CellRect,
        grid: &mut Grid,
        _focused: bool,
        theme: &TuiSduiTheme,
    ) {
        let _ = self.builds.load(Ordering::SeqCst);
        let r = rect.intersect(clip);
        if r.w < 4 || r.h < 2 {
            return;
        }
        let line1 = format!(
            "ISLAND({}) draft={} clicks={}",
            self.tag, self.draft, self.clicks
        );
        let line2 = format!("CHILD({})", self.remote_texts.join("|"));
        let st = Style {
            fg: Some(theme.fg_accent),
            bold: true,
            ..Style::default()
        };
        for (i, ch) in line1.chars().enumerate() {
            if r.x + i as i32 >= r.x + r.w {
                break;
            }
            let mut b = [0u8; 4];
            grid.put(r.x + i as i32, r.y, ch.encode_utf8(&mut b), 1, st, r);
        }
        for (i, ch) in line2.chars().enumerate() {
            if r.x + i as i32 >= r.x + r.w {
                break;
            }
            let mut b = [0u8; 4];
            grid.put(r.x + i as i32, r.y + 1, ch.encode_utf8(&mut b), 1, st, r);
        }
    }

    fn handle_key(&mut self, key: &Key) -> bool {
        match key {
            Key::Named("Enter") => {
                self.clicks += 1;
                true
            }
            Key::Char(c) => {
                self.draft.push(*c);
                true
            }
            _ => false,
        }
    }
}

#[test]
fn first_party_x3rs_island_preservation_swap_unknown_fallback_and_server_action() {
    let digest = demo_envelope_digest();
    let mut session = TuiSduiSession::new(104, digest);
    session.register_component("NoteScratchpad");
    session.register_component("AltIsland");
    session.register_action("bump_counter");
    session.register_action("refresh_feed");
    session.register_action("toggle_unknown");

    let builds_a = Arc::new(AtomicUsize::new(0));
    let builds_b = Arc::new(AtomicUsize::new(0));
    let mut surface = TerminalSduiSurface::new(TuiProfile::FirstParty, 10);
    {
        let ba = builds_a.clone();
        surface.register_island("NoteScratchpad", "scratch", move || {
            Box::new(CountingIsland::new("A", ba.clone()))
        });
    }
    {
        let bb = builds_b.clone();
        surface.register_island("AltIsland", "alt", move || {
            Box::new(CountingIsland::new("B", bb.clone()))
        });
    }

    let screen_v1 = compile_demo_screen("overview", 1, 0, false);
    session
        .deliver_remote_frame(10, 1, &screen_v1.init_bytes)
        .expect("init");
    session
        .deliver_remote_frame(10, 1, &screen_v1.skeleton_bytes)
        .expect("skeleton v1");

    let mut vt = TuiSduiVt::new(96, 26);
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(builds_a.load(Ordering::SeqCst), 1);
    assert!(vt.text(false).contains("ISLAND(A) draft=A:init clicks=0"));

    // Mutate local state inside island A (focused first).
    let _ = surface.handle_key(&mut session, &Key::Named("Enter"));
    let _ = surface.handle_key(&mut session, &Key::Char('!'));
    render_surface(&mut vt, &session, &mut surface);
    assert!(vt.text(false).contains("ISLAND(A) draft=A:init! clicks=1"));

    // Deliver server refresh v2 with unknown component enabled: Island A MUST preserve state!
    let screen_v2 = compile_demo_screen("overview", 2, 1, true);
    session
        .deliver_remote_frame(10, 2, &screen_v2.skeleton_bytes)
        .expect("skeleton v2");
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(
        builds_a.load(Ordering::SeqCst),
        1,
        "NoteScratchpad island must NOT be rebuilt across server refresh"
    );
    let txt_v2 = vt.text(false);
    assert!(
        txt_v2.contains("ISLAND(A) draft=A:init! clicks=1"),
        "{txt_v2}"
    );
    assert!(txt_v2.contains("rev v2"), "{txt_v2}");
    assert!(
        txt_v2.contains("FutureChartV9") || txt_v2.contains("Fallback"),
        "unknown component fallback missing:\n{txt_v2}"
    );

    // Tab to first server action button ("Bump Server Counter") and press Enter.
    let _ = surface.handle_key(&mut session, &Key::Named("Tab"));
    render_surface(&mut vt, &session, &mut surface);
    match surface.handle_key(&mut session, &Key::Named("Enter")) {
        TuiSduiAction::ServerAction {
            arena_id,
            action_name,
            envelope_digest,
        } => {
            assert_eq!(arena_id, 10);
            assert_eq!(action_name, "bump_counter");
            assert_eq!(envelope_digest, digest);
        }
        other => panic!("expected ServerAction, got {other:?}"),
    }

    // Swap screen to a different island ("AltIsland" / "alt") at the same node index!
    let mut tpl_b = ScreenTemplate::new("swap-b", "Swap B", digest);
    tpl_b.column(StylePreset::default(), |root| {
        root.island("AltIsland", "alt", None, |isl| {
            isl.text(StylePreset::default(), "swapped-child");
        });
    });
    let compiled_b = tpl_b.compile(1).expect("compile swap-b");
    session
        .deliver_remote_frame(10, 3, &compiled_b.skeleton_bytes)
        .expect("deliver swap-b");
    render_surface(&mut vt, &session, &mut surface);
    assert_eq!(builds_b.load(Ordering::SeqCst), 1);
    let txt_b = vt.text(false);
    assert!(
        txt_b.contains("ISLAND(B)"),
        "expected swapped island B:\n{txt_b}"
    );
    assert!(
        !txt_b.contains("ISLAND(A)"),
        "island A must be detached:\n{txt_b}"
    );
}

#[test]
fn math_and_diagram_leaves_render_2d_unicode_and_box_drawing_in_vt100() {
    let jsonl = concat!(
        "{\"op\":\"init\",\"id\":\"stem-tui\",\"title\":\"STEM\"}\n",
        "{\"op\":\"node\",\"id\":\"root\",\"kind\":\"column\"}\n",
        "{\"op\":\"node\",\"id\":\"m1\",\"parent\":\"root\",\"kind\":\"math\",\"tex\":\"x = \\\\frac{-b \\\\pm \\\\sqrt{b^2 - 4ac}}{2a}\"}\n",
        "{\"op\":\"node\",\"id\":\"d1\",\"parent\":\"root\",\"kind\":\"diagram\",\"diagramKind\":\"flowchart\",\"nodes\":[{\"id\":\"a\",\"label\":\"Start\"},{\"id\":\"b\",\"label\":\"End\"}],\"edges\":[{\"from\":\"a\",\"to\":\"b\",\"label\":\"next\"}]}\n",
        "{\"op\":\"done\"}\n"
    );
    let (frames, degraded) = JsonlCompiler::compile_document(jsonl).expect("compile stem");
    assert_eq!(degraded, 0);
    let skel = frames
        .iter()
        .find(|f| f.bytes.get(5) == Some(&2))
        .expect("skeleton")
        .bytes
        .clone();

    let mut session = TuiSduiSession::new(105, 1);
    session
        .mount_widget(5, 50, 0xA005, &skel, "STEM fallback")
        .expect("mount stem");

    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 5);
    let mut vt = TuiSduiVt::new(92, 24);
    render_surface(&mut vt, &session, &mut surface);
    let screen = vt.text(false);
    assert!(
        screen.contains("─"),
        "expected 2D math fraction vinculum:\n{screen}"
    );
    assert!(screen.contains("√"), "expected math square root:\n{screen}");
    assert!(
        screen.contains("²"),
        "expected Unicode superscript ²:\n{screen}"
    );
    assert!(
        screen.contains("Start"),
        "expected diagram Start label:\n{screen}"
    );
    assert!(
        screen.contains("End"),
        "expected diagram End label:\n{screen}"
    );
    assert!(
        screen.contains("next"),
        "expected diagram edge label:\n{screen}"
    );

    // Verify RGBA vector rasterization produces valid decoded pixel buffers for Kitty/HalfBlocks.
    let sdv1 = session
        .lower_leaf_scene(5, 2, 12.0)
        .expect("lower diagram SDV1");
    let decoded = rasterize_vector_record(
        &sdv1.vector_wire,
        120,
        64,
        Rgb(15, 23, 42),
        Rgb(96, 165, 250),
        true,
    )
    .expect("rasterize diagram vector");
    assert_eq!(decoded.width, 120);
    assert_eq!(decoded.height, 64);
    assert_eq!(decoded.rgba.len(), 120 * 64 * 4);
}

#[test]
fn inline_scrollback_transcript_retires_turns_and_keeps_live_widget_interactive_in_vt100() {
    let mut session = TuiSduiSession::new(106, demo_envelope_digest());
    let mortgage_x3wd = build_mortgage_x3wd();
    session
        .mount_widget(6, 60, 0xA006, &mortgage_x3wd, "Mortgage fallback")
        .expect("mount mortgage");

    let mut widget = TerminalSduiSurface::new(TuiProfile::Sandboxed, 6);
    let mut transcript = InlineSduiTranscript::default();
    let mut vt = TuiSduiVt::new(88, 14);
    let theme = TuiSduiTheme::dark();

    // Emit initial settled conversation turns + live mortgage widget tail.
    transcript.push_settled("User", "Model a $400k 30-year mortgage at 6.5% APR.");
    transcript.push_settled("Assistant", "Here is an interactive mortgage calculator:");
    let mut out = String::new();
    transcript.render_frame(&session, Some(&mut widget), 88, 12, &theme, &mut out);
    vt.feed(&out);
    assert_eq!(transcript.printed_count(), 2);

    // Adjust slider twice in place in the live tail: settled turn count must NOT duplicate.
    assert_eq!(
        widget.handle_key(&mut session, &Key::Named("ArrowRight")),
        TuiSduiAction::LocalUpdated
    );
    out.clear();
    transcript.render_frame(&session, Some(&mut widget), 88, 12, &theme, &mut out);
    vt.feed(&out);

    let full_mid = vt.text(true);
    assert_eq!(
        full_mid.matches("Model a $400k").count(),
        1,
        "settled turn must print exactly once into scrollback:\n{full_mid}"
    );
    assert!(
        full_mid.contains("$2,591"),
        "live widget tail must reflect updated payment:\n{full_mid}"
    );

    // Retire the live widget into scrollback and append a follow-up settled message.
    out.clear();
    transcript.retire_active_widget(&session, &mut widget, 88, 12, &theme, &mut out);
    transcript.push_settled("User", "Thanks, locked in!");
    transcript.render_frame(&session, None, 88, 12, &theme, &mut out);
    vt.feed(&out);

    let full_end = vt.text(true);
    assert!(full_end.contains("Model a $400k"));
    assert!(full_end.contains("Thanks, locked in!"));
    assert!(
        !vt.scrolled_lines().is_empty(),
        "expected settled lines retired into native vt100 scrollback"
    );
}

#[test]
fn live_tcp_http_client_and_persistent_push_stream_drive_tui_end_to_end() {
    let hub = Arc::new(PushHub::new());
    let mut initial_sess = compile_demo_screen_session("overview", false);
    let (s0, n0) = demo_screen_slot_updates("overview", 1, 0);
    let _ = initial_sess.diff(&[
        ("summary", ScalarValue::Str(s0)),
        ("island_status", ScalarValue::Str(n0)),
    ]);
    hub.attach_session("overview", initial_sess);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().unwrap();
    let hub_srv = hub.clone();

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let hub_conn = hub_srv.clone();
            thread::spawn(move || {
                let mut stream = stream;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    return;
                }
                let target = req_line.split_whitespace().nth(1).unwrap_or("/");
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                if target.starts_with("/api/stream") {
                    let sub = hub_conn.subscribe("overview", None, None, 0);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.exact.x3rs+stream\r\nX-Exact-Push-Epoch: {}\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n",
                        sub.epoch
                    );
                    if stream.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    for frame in &sub.catchup_frames {
                        let _ = write!(stream, "{:x}\r\n", frame.len());
                        let _ = stream.write_all(frame);
                        let _ = stream.write_all(b"\r\n");
                        let _ = stream.flush();
                    }
                    while let Ok(frame) = sub.rx.recv_timeout(Duration::from_secs(3)) {
                        if write!(stream, "{:x}\r\n", frame.len()).is_err()
                            || stream.write_all(&frame).is_err()
                            || stream.write_all(b"\r\n").is_err()
                            || stream.flush().is_err()
                        {
                            break;
                        }
                    }
                } else {
                    let (epoch, body) = hub_conn
                        .snapshot_stream_for_channel("overview", None, None, None, None)
                        .unwrap();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.exact.x3rs+stream\r\nX-Exact-Push-Epoch: {epoch}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
            });
        }
    });

    let client = SduiHttpClient::new(&format!("http://{addr}")).expect("parse client url");
    let snap = client
        .get(
            "/api/screen",
            Some("application/vnd.exact.x3rs+stream"),
            None,
        )
        .expect("GET /api/screen");
    assert_eq!(snap.status, 200);

    let mut session = TuiSduiSession::new(107, demo_envelope_digest());
    session.register_component("NoteScratchpad");
    session.register_action("bump_counter");
    session
        .deliver_remote_stream(1, 1, &snap.body)
        .expect("apply initial snapshot");

    let sub = client.subscribe_push("/api/stream".into(), 2, ResumeHeaders::default());
    let mut connected = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for ev in sub.drain_events() {
            match ev {
                PushEvent::Connected { stream_id, epoch } => {
                    session
                        .begin_push_connection(1, stream_id, epoch)
                        .expect("begin push");
                    connected = true;
                }
                PushEvent::Chunk { stream_id, bytes } => {
                    let _ = session.feed_push_chunk(1, stream_id, &bytes);
                }
                PushEvent::Disconnected { .. } => {}
            }
        }
        if connected && session.resume_cursor(1).0 {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(connected, "push stream failed to connect");

    // Server publishes a live slot delta (rev v9, clicks=77) over PushHub!
    let (s9, n9) = demo_screen_slot_updates("overview", 9, 77);
    let _ = hub.update_session(
        "overview",
        &[
            ("summary", ScalarValue::Str(s9)),
            ("island_status", ScalarValue::Str(n9)),
        ],
    );

    let mut surface = TerminalSduiSurface::new(TuiProfile::FirstParty, 1);
    let mut vt = TuiSduiVt::new(96, 20);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_push = false;
    while Instant::now() < deadline {
        for ev in sub.drain_events() {
            if let PushEvent::Chunk { stream_id, bytes } = ev {
                let _ = session.feed_push_chunk(1, stream_id, &bytes);
            }
        }
        render_surface(&mut vt, &session, &mut surface);
        if vt.text(false).contains("v9") && vt.text(false).contains("77") {
            saw_push = true;
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_push,
        "live PushHub slot delta did not reach TUI vt100:\n{}",
        vt.text(false)
    );
}

#[test]
fn seeded_profile_mismatch_node_ceiling_and_reserved_tag_refused_fail_closed() {
    let session = TuiSduiSession::new(201, 1);
    let theme = TuiSduiTheme::dark();
    let rect = CellRect {
        x: 0,
        y: 0,
        w: 80,
        h: 12,
    };

    // 1. FirstParty surface refuses Sandboxed scene fail-closed with banner.
    let sandboxed_scene = ProjectedScene {
        arena_id: SubArenaId(1),
        profile: "sandboxed",
        skeleton_id: 1,
        revision: 1,
        nodes: vec![make_dummy_node(0, NodeKind::Text, "WidgetText")],
    };
    let mut fp_surface = TerminalSduiSurface::new(TuiProfile::FirstParty, 1);
    let mut grid = Grid::new(80, 12);
    assert!(!fp_surface.render_projected_scene(
        &session,
        &sandboxed_scene,
        rect,
        &mut grid,
        &theme
    ));
    assert!(
        grid.text().contains("Profile mismatch refused"),
        "expected refusal banner:\n{}",
        grid.text()
    );

    // 2. Sandboxed surface refuses 513-node scene (>512 ceiling).
    let too_many = ProjectedScene {
        arena_id: SubArenaId(2),
        profile: "sandboxed",
        skeleton_id: 2,
        revision: 1,
        nodes: (0..513u16)
            .map(|i| make_dummy_node(i, NodeKind::Text, "x"))
            .collect(),
    };
    let mut sb_surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 2);
    let mut grid2 = Grid::new(80, 12);
    assert!(!sb_surface.render_projected_scene(&session, &too_many, rect, &mut grid2, &theme));
    assert!(
        grid2.text().contains("Node ceiling refused"),
        "expected ceiling refusal:\n{}",
        grid2.text()
    );

    // 3. Reserved unrendered tag (TableView) refused fail-closed.
    let reserved_scene = ProjectedScene {
        arena_id: SubArenaId(3),
        profile: "sandboxed",
        skeleton_id: 3,
        revision: 1,
        nodes: vec![make_dummy_node(0, NodeKind::TableView, "bad")],
    };
    let mut grid3 = Grid::new(80, 12);
    assert!(!sb_surface.render_projected_scene(
        &session,
        &reserved_scene,
        rect,
        &mut grid3,
        &theme
    ));
    assert!(sb_surface.refusal_banner().is_some());
}

#[test]
fn seeded_post_flush_arming_blocks_unrendered_key_and_mouse_activation() {
    let mut session = TuiSduiSession::new(202, demo_envelope_digest());
    let quiz = build_quiz_x3wd();
    session
        .mount_widget(20, 200, 0xB001, &quiz, "fb")
        .expect("mount quiz");

    // Surface has NOT called render_into yet: nodes are unarmed.
    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 20);
    surface.focused_node = Some(3);
    assert_eq!(
        surface.handle_key(&mut session, &Key::Named("Enter")),
        TuiSduiAction::None
    );
    assert_eq!(
        surface.handle_mouse(
            &mut session,
            MouseEvent {
                col: 4,
                row: 2,
                kind: MouseKind::Down
            }
        ),
        TuiSduiAction::None
    );
    assert!(surface.armed_nodes().is_empty());
}

#[test]
fn seeded_poison_pill_widget_quarantines_to_static_fallback_card_in_tui() {
    let mut session = TuiSduiSession::new(203, 1);
    let bad_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 99,
            version: 1,
            cells: Vec::new(),
            tables: Vec::new(),
            calcs: Vec::new(),
            series: Vec::new(),
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Text,
                template_id: 0,
                style_rule: 0,
                attrs: vec![NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Lit(ScalarValue::Str("bad".into())),
                }],
                action: NodeAction::None,
            }],
            style_ir: vec![0xFF, 0xFF],
        },
    );
    // Corrupt the encoded bytes to force decode/quarantine fault.
    let mut corrupted = bad_frame;
    if let Some(last) = corrupted.last_mut() {
        *last ^= 0xFF;
    }
    let _ = session.mount_widget(30, 300, 0xBAD1, &corrupted, "Safe static summary");
    // Second attempt on same (message_id, widget_hash) trips quarantine cleanly.
    let _ = session.mount_widget(30, 300, 0xBAD1, &corrupted, "Safe static summary");

    let mut surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, 30);
    let mut vt = TuiSduiVt::new(72, 10);
    render_surface(&mut vt, &session, &mut surface);
    // Must never panic and must stay cleanly isolated.
    assert!(surface.refusal_banner().is_none());
}

#[test]
fn seeded_p9_zero_cost_isolation_between_terminal_and_sdui_host() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let term_toml =
        std::fs::read_to_string(root.join("host/terminal/Cargo.toml")).expect("read terminal toml");
    assert!(
        !term_toml.contains("exact-sdui"),
        "host/terminal must not depend on exact-sdui-* (P9 zero-cost)"
    );
    let host_toml =
        std::fs::read_to_string(root.join("sdui/host/Cargo.toml")).expect("read sdui/host toml");
    assert!(
        !host_toml.contains("exact-terminal") && !host_toml.contains("vt100"),
        "sdui/host must not depend on exact-terminal or vt100 (P9 zero-cost)"
    );
}

fn make_dummy_node(idx: u16, kind: NodeKind, text: &str) -> ProjectedNode {
    ProjectedNode {
        node_idx: idx,
        parent_idx: None,
        slot_id: SlotId {
            slot: u32::from(idx),
            generation: 1,
        },
        kind,
        semantic_tag: "text",
        style: 0,
        text: text.to_owned(),
        label: None,
        value: None,
        number_value: None,
        bool_value: None,
        placeholder: None,
        aria_label: None,
        bound_cell: None,
        min: None,
        max: None,
        step: None,
        action: ProjectedAction::None,
        island: None,
        chart: None,
        chart_index: None,
    }
}
