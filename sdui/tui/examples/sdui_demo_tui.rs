//! Live interactive Terminal UI client for `apps/sdui-demo` (`LLP 1210.000`, `LLP 1211`).
//!
//! Usage:
//!   1. Start the shared SDUI server:
//!      `cargo run -p exact-sdui-server --example sdui_demo_server`
//!   2. Launch the TUI client:
//!      `cargo run -p exact-sdui-tui --example sdui_demo_tui`
//!      (or `--url http://127.0.0.1:8787`)

use exact_sdui_tui::{
    GraphicsMode, PushEvent, PushStreamSubscription, ResumeHeaders, SduiHttpClient, TerminalIsland,
    TerminalSduiSurface, TuiApp, TuiProfile, TuiSduiAction, TuiSduiSession, TuiSduiTheme,
};
use exact_sdui_wire::{Frame, NodeAttr, NodeKind, Profile, WireNode};
use exact_terminal::{After, CellRect, Grid, Key, MouseEvent, MouseKind, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const ARENA_REMOTE: u32 = 1;
const ARENA_MORTGAGE: u32 = 2;
const ARENA_QUIZ: u32 = 3;
const ARENA_STEM: u32 = 4;

fn put_str(grid: &mut Grid, x: i32, y: i32, s: &str, style: Style, clip: CellRect) {
    let mut cx = x;
    for g in s.graphemes(true) {
        if g.chars().all(|c| c.is_control()) {
            continue;
        }
        let w = UnicodeWidthStr::width(g).clamp(1, 2);
        if cx + w as i32 > clip.x + clip.w {
            break;
        }
        if cx >= clip.x {
            grid.put(cx, y, g, w, style, clip);
        }
        cx += w as i32;
    }
}

/// Persistent FirstParty Client Island (`NoteScratchpad`) whose local draft and click counter
/// survive live `X3RS` server refreshes, actions, and background push frames.
struct NoteScratchpadIsland {
    draft: String,
    local_clicks: u32,
    remote_status: String,
}

impl NoteScratchpadIsland {
    fn new() -> Self {
        Self {
            draft: "Local TUI island draft".into(),
            local_clicks: 0,
            remote_status: String::new(),
        }
    }
}

impl TerminalIsland for NoteScratchpadIsland {
    fn min_height(&self) -> i32 {
        6
    }

    fn update_remote_children(&mut self, texts: &[String]) {
        self.remote_status = texts.join(" · ");
    }

    fn render(
        &self,
        rect: CellRect,
        clip: CellRect,
        grid: &mut Grid,
        focused: bool,
        theme: &TuiSduiTheme,
    ) {
        let r = rect.intersect(clip);
        if r.w < 10 || r.h < 4 {
            return;
        }
        grid.fill(r, clip, theme.bg_accent_soft);
        let border_style = Style {
            fg: Some(if focused {
                theme.border_focus
            } else {
                theme.fg_accent
            }),
            bg: Some(theme.bg_accent_soft),
            bold: focused,
            ..Style::default()
        };
        let (x0, y0, x1, y1) = (rect.x, rect.y, rect.x + rect.w - 1, rect.y + rect.h - 1);
        grid.put(x0, y0, "╭", 1, border_style, clip);
        grid.put(x1, y0, "╮", 1, border_style, clip);
        grid.put(x0, y1, "╰", 1, border_style, clip);
        grid.put(x1, y1, "╯", 1, border_style, clip);
        for x in (x0 + 1)..x1 {
            grid.put(x, y0, "─", 1, border_style, clip);
            grid.put(x, y1, "─", 1, border_style, clip);
        }
        for y in (y0 + 1)..y1 {
            grid.put(x0, y, "│", 1, border_style, clip);
            grid.put(x1, y, "│", 1, border_style, clip);
        }
        let title = if focused {
            "▸ Client Island: NoteScratchpad (type to edit, Enter: +1 local click)"
        } else {
            "  Client Island: NoteScratchpad (state preserved across server refreshes)"
        };
        put_str(grid, rect.x + 2, rect.y + 1, title, border_style, clip);
        put_str(
            grid,
            rect.x + 2,
            rect.y + 2,
            &format!(
                "Draft: {}  |  Local clicks: {}",
                self.draft, self.local_clicks
            ),
            Style {
                fg: Some(theme.fg),
                bg: Some(theme.bg_accent_soft),
                bold: true,
                ..Style::default()
            },
            clip,
        );
        if !self.remote_status.is_empty() && rect.h >= 5 {
            put_str(
                grid,
                rect.x + 2,
                rect.y + 3,
                &format!("Remote slot: {}", self.remote_status),
                Style {
                    fg: Some(theme.fg_muted),
                    bg: Some(theme.bg_accent_soft),
                    faint: true,
                    ..Style::default()
                },
                clip,
            );
        }
    }

    fn handle_key(&mut self, key: &Key) -> bool {
        match key {
            Key::Named("Enter") => {
                self.local_clicks += 1;
                true
            }
            Key::Named("Backspace") => {
                self.draft.pop();
                true
            }
            Key::Char(c) if !c.is_control() => {
                if self.draft.len() < 80 {
                    self.draft.push(*c);
                }
                true
            }
            _ => false,
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, _rect: CellRect) -> bool {
        if mouse.kind == MouseKind::Down {
            self.local_clicks += 1;
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DemoTab {
    LiveFeed,
    Widgets,
    StemAndSandbox,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WidgetPane {
    Mortgage,
    Quiz,
}

struct DemoTuiApp {
    client: SduiHttpClient,
    session: TuiSduiSession,
    remote_surface: TerminalSduiSurface,
    mortgage_surface: TerminalSduiSurface,
    quiz_surface: TerminalSduiSurface,
    stem_surface: TerminalSduiSurface,
    tab: DemoTab,
    widget_pane: WidgetPane,
    section: &'static str,
    next_stream_id: u64,
    push_sub: Option<PushStreamSubscription>,
    push_status: String,
    reconnect_at: Option<std::time::Instant>,
    toast: String,
}

impl DemoTuiApp {
    fn connect(base_url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let client = SduiHttpClient::new(base_url)?;
        let meta_resp = client.get("/api/meta", Some("application/json"), None)?;
        if meta_resp.status != 200 {
            return Err(format!("GET /api/meta returned HTTP {}", meta_resp.status).into());
        }
        let meta: serde_json::Value = serde_json::from_slice(&meta_resp.body)?;
        let digest = meta["envelopeDigest"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or("missing envelopeDigest in /api/meta")?;

        let mut session = TuiSduiSession::new(0x5455_4901, digest);
        session.register_component("NoteScratchpad");
        session.register_action("bump_counter");
        session.register_action("refresh_feed");
        session.register_action("toggle_unknown");

        let mut remote_surface = TerminalSduiSurface::new(TuiProfile::FirstParty, ARENA_REMOTE);
        remote_surface.register_island("NoteScratchpad", "scratch", || {
            Box::new(NoteScratchpadIsland::new())
        });
        let mortgage_surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, ARENA_MORTGAGE);
        let quiz_surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, ARENA_QUIZ);
        let stem_surface = TerminalSduiSurface::new(TuiProfile::Sandboxed, ARENA_STEM);

        let mut app = Self {
            client,
            session,
            remote_surface,
            mortgage_surface,
            quiz_surface,
            stem_surface,
            tab: DemoTab::LiveFeed,
            widget_pane: WidgetPane::Mortgage,
            section: "overview",
            next_stream_id: 1,
            push_sub: None,
            push_status: "connecting...".into(),
            reconnect_at: None,
            toast: format!("Connected to {base_url}"),
        };
        app.load_section("overview");
        app.load_widgets();
        Ok(app)
    }

    fn load_section(&mut self, section: &'static str) {
        self.section = section;
        let path = format!("/api/screen?section={section}");
        match self
            .client
            .get(&path, Some("application/vnd.exact.x3rs+stream"), None)
        {
            Ok(resp) if resp.status == 200 => {
                let sid = self.next_stream_id;
                self.next_stream_id += 1;
                let res = if resp.content_type.contains("x3rs+stream") {
                    self.session
                        .deliver_remote_stream(ARENA_REMOTE, sid, &resp.body)
                } else {
                    self.session
                        .deliver_remote_frame(ARENA_REMOTE, sid, &resp.body)
                };
                match res {
                    Ok(_) => self.toast = format!("Loaded X3RS section '{section}'"),
                    Err(e) => self.toast = format!("X3RS error: {e}"),
                }
            }
            Ok(resp) => self.toast = format!("GET {path} -> HTTP {}", resp.status),
            Err(e) => self.toast = format!("Fetch error: {e}"),
        }
        self.resubscribe_push();
    }

    fn resubscribe_push(&mut self) {
        let sid = self.next_stream_id;
        self.next_stream_id += 1;
        let (has_skel, epoch, skel_id, last_seq) = self.session.resume_cursor(ARENA_REMOTE);
        let sub = self.client.subscribe_push(
            format!("/api/stream?section={}", self.section),
            sid,
            ResumeHeaders {
                has_skeleton: has_skel,
                push_epoch: epoch,
                skeleton_id: skel_id,
                last_seq,
            },
        );
        self.push_sub = Some(sub);
        self.reconnect_at = None;
        self.push_status = format!("subscribing ({})...", self.section);
    }

    fn load_widgets(&mut self) {
        if let Ok(resp) = self.client.get(
            "/api/widget/mortgage",
            Some("application/vnd.exact.x3wd+bin"),
            None,
        ) {
            if resp.status == 200 {
                let _ = self.session.mount_widget(
                    ARENA_MORTGAGE,
                    1001,
                    0x4D4F_5254,
                    &resp.body,
                    "Mortgage Calculator fallback",
                );
            }
        }
        if let Ok(resp) = self.client.get(
            "/api/widget/quiz",
            Some("application/vnd.exact.x3wd+bin"),
            None,
        ) {
            if resp.status == 200 {
                let _ = self.session.mount_widget(
                    ARENA_QUIZ,
                    1002,
                    0x5155_495A,
                    &resp.body,
                    "SDUI Quiz fallback",
                );
            }
        }
        if let Ok(resp) =
            self.client
                .get("/api/widget/math-diagram", Some("application/json"), None)
        {
            if resp.status == 200 {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                    if let Some(frame) = build_stem_preview_x3wd(&val, &self.client.base_url) {
                        let _ = self.session.mount_widget(
                            ARENA_STEM,
                            1003,
                            0x5354_454D,
                            &frame,
                            "STEM + Sandbox fallback",
                        );
                    }
                }
            }
        }
    }

    fn dispatch_server_action(&mut self, action_name: &str) {
        let (has_skel, epoch, skel_id, last_seq) = self.session.resume_cursor(ARENA_REMOTE);
        let path = format!("/api/action?name={action_name}&section={}", self.section);
        match self.client.post(
            &path,
            Some("application/vnd.exact.x3rs+stream"),
            Some(ResumeHeaders {
                has_skeleton: has_skel,
                push_epoch: epoch,
                skeleton_id: skel_id,
                last_seq,
            }),
            None,
        ) {
            Ok(resp) if resp.status == 200 => {
                let sid = self.next_stream_id;
                self.next_stream_id += 1;
                let _ = self
                    .session
                    .deliver_remote_stream(ARENA_REMOTE, sid, &resp.body);
                self.toast = format!("Server Action '{action_name}' committed");
                self.resubscribe_push();
            }
            Ok(resp) => self.toast = format!("Action '{action_name}' HTTP {}", resp.status),
            Err(e) => self.toast = format!("Action error: {e}"),
        }
    }

    fn handle_surface_action(&mut self, action: TuiSduiAction) {
        match action {
            TuiSduiAction::None | TuiSduiAction::LocalUpdated => {}
            TuiSduiAction::WidgetEvent {
                action,
                payload_json,
                ..
            } => {
                self.toast = format!("WidgetEvent '{action}': {payload_json}");
            }
            TuiSduiAction::ServerAction { action_name, .. } => {
                self.dispatch_server_action(&action_name);
            }
            TuiSduiAction::OpenExternal { url, title } => {
                self.toast = format!("Safe terminal fallback (0 WebViews): open {title} -> {url}");
            }
        }
    }
}

impl TuiApp for DemoTuiApp {
    fn poll(&mut self) -> bool {
        let mut changed = false;
        let events = self
            .push_sub
            .as_ref()
            .map(PushStreamSubscription::drain_events)
            .unwrap_or_default();
        for ev in events {
            match ev {
                PushEvent::Connected { stream_id, epoch } => {
                    let _ = self
                        .session
                        .begin_push_connection(ARENA_REMOTE, stream_id, epoch);
                    self.push_status = format!("LIVE #{:06x}", epoch & 0xFF_FFFF);
                    changed = true;
                }
                PushEvent::Chunk { stream_id, bytes } => {
                    if let Ok((applied, _)) =
                        self.session
                            .feed_push_chunk(ARENA_REMOTE, stream_id, &bytes)
                    {
                        if applied > 0 {
                            let (_, epoch, _, seq) = self.session.resume_cursor(ARENA_REMOTE);
                            self.push_status = format!("LIVE #{:06x} seq={seq}", epoch & 0xFF_FFFF);
                            changed = true;
                        }
                    }
                }
                PushEvent::Disconnected { reason, .. } => {
                    self.push_status = format!("reconnecting ({reason})...");
                    self.reconnect_at =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(120));
                    changed = true;
                }
            }
        }
        if let Some(when) = self.reconnect_at {
            if std::time::Instant::now() >= when {
                self.resubscribe_push();
                changed = true;
            }
        }
        self.remote_surface.tick();
        changed
    }

    fn render(&mut self, grid: &mut Grid, theme: &TuiSduiTheme) {
        let bounds = grid.bounds();
        grid.fill(bounds, bounds, theme.bg_canvas);

        // Top tab bar (row 0) + sub-bar (row 1).
        let bar_rect = CellRect {
            x: 0,
            y: 0,
            w: bounds.w,
            h: 1,
        };
        grid.fill(bar_rect, bounds, theme.bg_elevated);
        let tab_label = |active: bool| -> Style {
            if active {
                Style {
                    fg: Some(theme.fg_inverse),
                    bg: Some(theme.fg_accent),
                    bold: true,
                    ..Style::default()
                }
            } else {
                Style {
                    fg: Some(theme.fg),
                    bg: Some(theme.bg_elevated),
                    ..Style::default()
                }
            }
        };
        let mut cx = 1;
        for (t, text) in [
            (DemoTab::LiveFeed, " [1] Live Feed (X3RS) "),
            (DemoTab::Widgets, " [2] Widgets (X3WD) "),
            (DemoTab::StemAndSandbox, " [3] STEM + Sandbox "),
        ] {
            put_str(grid, cx, 0, text, tab_label(self.tab == t), bounds);
            cx += UnicodeWidthStr::width(text) as i32 + 1;
        }
        let status_pill = format!("Push: {} ", self.push_status);
        let sx = (bounds.w - UnicodeWidthStr::width(status_pill.as_str()) as i32).max(cx + 1);
        put_str(
            grid,
            sx,
            0,
            &status_pill,
            Style {
                fg: Some(theme.fg_success),
                bg: Some(theme.bg_elevated),
                ..Style::default()
            },
            bounds,
        );

        let sub_hint = match self.tab {
            DemoTab::LiveFeed => format!(
                " Section: [o]verview [f]inance [s]tudy (active: {})  |  Tab: focus island/buttons  |  Enter: trigger",
                self.section
            ),
            DemoTab::Widgets => format!(
                " Widget: [m]ortgage [z]quiz (active: {})  |  [g] graphics: {:?}  |  ←/→ adjust slider or scrub chart",
                match self.widget_pane {
                    WidgetPane::Mortgage => "Mortgage",
                    WidgetPane::Quiz => "Quiz",
                },
                self.mortgage_surface.graphics
            ),
            DemoTab::StemAndSandbox => {
                " Server-lowered <math> + <diagram> (SDV1) + Tier 2b zero-WebView preview card"
                    .into()
            }
        };
        put_str(
            grid,
            0,
            1,
            &sub_hint,
            Style {
                fg: Some(theme.fg_muted),
                bg: Some(theme.bg_canvas),
                faint: true,
                ..Style::default()
            },
            bounds,
        );

        // Main SDUI viewport (rows 2 .. bounds.h - 2).
        let body = CellRect {
            x: 1,
            y: 2,
            w: (bounds.w - 2).max(8),
            h: (bounds.h - 4).max(3),
        };
        let session = &self.session;
        match self.tab {
            DemoTab::LiveFeed => {
                self.remote_surface.render_into(session, body, grid, theme);
            }
            DemoTab::Widgets => match self.widget_pane {
                WidgetPane::Mortgage => {
                    self.mortgage_surface
                        .render_into(session, body, grid, theme);
                }
                WidgetPane::Quiz => {
                    self.quiz_surface.render_into(session, body, grid, theme);
                }
            },
            DemoTab::StemAndSandbox => {
                self.stem_surface.render_into(session, body, grid, theme);
            }
        }

        // Bottom toast + key guide.
        let footer_y = bounds.h - 2;
        if footer_y > 1 {
            let frect = CellRect {
                x: 0,
                y: footer_y,
                w: bounds.w,
                h: 2,
            };
            grid.fill(frect, bounds, theme.bg_subtle);
            put_str(
                grid,
                1,
                footer_y,
                &self.toast,
                Style {
                    fg: Some(theme.fg_accent),
                    bg: Some(theme.bg_subtle),
                    bold: true,
                    ..Style::default()
                },
                bounds,
            );
            put_str(
                grid,
                1,
                footer_y + 1,
                "1/2/3: tabs | Tab/Shift-Tab: focus | ←/→: adjust/scrub | Enter/Space: activate | q / Ctrl-C: quit",
                Style {
                    fg: Some(theme.fg_muted),
                    bg: Some(theme.bg_subtle),
                    faint: true,
                    ..Style::default()
                },
                bounds,
            );
        }
    }

    fn on_key(&mut self, key: Key) -> After {
        // Let focused Client Island consume text typing before global hotkeys fire.
        if self.tab == DemoTab::LiveFeed
            && !matches!(key, Key::Named("Tab") | Key::BackTab | Key::Ctrl(_))
        {
            let action = self.remote_surface.handle_key(&mut self.session, &key);
            if action != TuiSduiAction::None {
                self.handle_surface_action(action);
                return After::Continue;
            }
        }

        match &key {
            Key::Char('q') | Key::Ctrl('q') | Key::Named("Escape") => return After::Quit,
            Key::Char('1') => {
                self.tab = DemoTab::LiveFeed;
                return After::Continue;
            }
            Key::Char('2') => {
                self.tab = DemoTab::Widgets;
                return After::Continue;
            }
            Key::Char('3') => {
                self.tab = DemoTab::StemAndSandbox;
                return After::Continue;
            }
            Key::Char('o') if self.tab == DemoTab::LiveFeed => {
                self.load_section("overview");
                return After::Continue;
            }
            Key::Char('f') if self.tab == DemoTab::LiveFeed => {
                self.load_section("finance");
                return After::Continue;
            }
            Key::Char('s') if self.tab == DemoTab::LiveFeed => {
                self.load_section("study");
                return After::Continue;
            }
            Key::Char('m') if self.tab == DemoTab::Widgets => {
                self.widget_pane = WidgetPane::Mortgage;
                return After::Continue;
            }
            Key::Char('z') if self.tab == DemoTab::Widgets => {
                self.widget_pane = WidgetPane::Quiz;
                return After::Continue;
            }
            Key::Char('g') => {
                let next = match self.mortgage_surface.graphics {
                    GraphicsMode::Unicode => GraphicsMode::HalfBlocks,
                    GraphicsMode::HalfBlocks => GraphicsMode::Unicode,
                };
                self.mortgage_surface.graphics = next;
                self.stem_surface.graphics = next;
                self.toast = format!("Switched leaf graphics mode -> {next:?}");
                return After::Continue;
            }
            _ => {}
        }

        let action = match self.tab {
            DemoTab::LiveFeed => self.remote_surface.handle_key(&mut self.session, &key),
            DemoTab::Widgets => match self.widget_pane {
                WidgetPane::Mortgage => self.mortgage_surface.handle_key(&mut self.session, &key),
                WidgetPane::Quiz => self.quiz_surface.handle_key(&mut self.session, &key),
            },
            DemoTab::StemAndSandbox => self.stem_surface.handle_key(&mut self.session, &key),
        };
        self.handle_surface_action(action);
        After::Continue
    }

    fn on_mouse(&mut self, mouse: MouseEvent) -> After {
        let action = match self.tab {
            DemoTab::LiveFeed => self.remote_surface.handle_mouse(&mut self.session, mouse),
            DemoTab::Widgets => match self.widget_pane {
                WidgetPane::Mortgage => {
                    self.mortgage_surface.handle_mouse(&mut self.session, mouse)
                }
                WidgetPane::Quiz => self.quiz_surface.handle_mouse(&mut self.session, mouse),
            },
            DemoTab::StemAndSandbox => self.stem_surface.handle_mouse(&mut self.session, mouse),
        };
        self.handle_surface_action(action);
        After::Continue
    }

    fn on_paste(&mut self, text: &str) -> After {
        let action = match self.tab {
            DemoTab::LiveFeed => self.remote_surface.handle_paste(&mut self.session, text),
            DemoTab::Widgets => match self.widget_pane {
                WidgetPane::Mortgage => self.mortgage_surface.handle_paste(&mut self.session, text),
                WidgetPane::Quiz => self.quiz_surface.handle_paste(&mut self.session, text),
            },
            DemoTab::StemAndSandbox => self.stem_surface.handle_paste(&mut self.session, text),
        };
        self.handle_surface_action(action);
        After::Continue
    }
}

/// Decode JSON `MathBox` AST emitted by `/api/widget/math-diagram` back into binary `MathAst`.
fn parse_math_box_json(v: &serde_json::Value) -> Option<exact_sdui_wire::math_layout::MathBox> {
    use exact_sdui_wire::math_layout::MathBox;
    match v["t"].as_str()? {
        "row" => {
            let items = v["items"]
                .as_array()?
                .iter()
                .filter_map(parse_math_box_json)
                .collect();
            Some(MathBox::Row(items))
        }
        "mi" => Some(MathBox::Ident(v["v"].as_str()?.to_owned())),
        "mn" => Some(MathBox::Number(v["v"].as_str()?.to_owned())),
        "mo" => Some(MathBox::Op(v["v"].as_str()?.to_owned())),
        "mtext" => Some(MathBox::Text(v["v"].as_str()?.to_owned())),
        "frac" => Some(MathBox::Frac {
            num: Box::new(parse_math_box_json(&v["num"])?),
            den: Box::new(parse_math_box_json(&v["den"])?),
        }),
        "sqrt" => Some(MathBox::Sqrt {
            body: Box::new(parse_math_box_json(&v["body"])?),
            index: v.get("index").and_then(parse_math_box_json).map(Box::new),
        }),
        "sup" => Some(MathBox::Sup {
            base: Box::new(parse_math_box_json(&v["base"])?),
            sup: Box::new(parse_math_box_json(&v["sup"])?),
        }),
        "sub" => Some(MathBox::Sub {
            base: Box::new(parse_math_box_json(&v["base"])?),
            sub: Box::new(parse_math_box_json(&v["sub"])?),
        }),
        "subsup" => Some(MathBox::SubSup {
            base: Box::new(parse_math_box_json(&v["base"])?),
            sub: Box::new(parse_math_box_json(&v["sub"])?),
            sup: Box::new(parse_math_box_json(&v["sup"])?),
        }),
        "delim" => Some(MathBox::Delimited {
            open: v["open"].as_str()?.to_owned(),
            body: Box::new(parse_math_box_json(&v["body"])?),
            close: v["close"].as_str()?.to_owned(),
        }),
        "matrix" => {
            let rows = v["rows"]
                .as_array()?
                .iter()
                .map(|row| {
                    row.as_array()
                        .map(|r| r.iter().filter_map(parse_math_box_json).collect())
                        .unwrap_or_default()
                })
                .collect();
            Some(MathBox::Matrix { rows })
        }
        _ => None,
    }
}

/// Package the `/api/widget/math-diagram` JSON payload + Tier 2b preview card into a valid
/// `Sandboxed` (`X3WD`) skeleton so `TerminalSduiSurface` renders `<math>`, `<diagram>`, and
/// `<preview-card>` through the exact same binary wire pipeline.
fn build_stem_preview_x3wd(val: &serde_json::Value, base_url: &str) -> Option<Vec<u8>> {
    use exact_sdui_wire::math_layout::{encode_diagram_labels, encode_math_ast, DiagramLabelRun};
    use exact_sdui_wire::{encode_frame, FormulaExpr, NodeAction, ScalarValue};
    use exact_vector::record::{
        try_encode, Align, Cap, Geometry, Join, Node, Paint, Record, Seg, Shape,
    };

    let ast = parse_math_box_json(&val["mathAst"])?;
    let math_bytes = encode_math_ast(&ast).ok()?;

    let diag = &val["diagram"];
    let diag_w = diag["width"].as_f64().unwrap_or(624.0) as f32;
    let diag_h = diag["height"].as_f64().unwrap_or(178.0) as f32;
    let labels: Vec<&str> = diag["labels"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|l| l["text"].as_str()).collect())
        .unwrap_or_default();

    let mut vec_nodes: Vec<Node> = Vec::new();
    let mut runs: Vec<DiagramLabelRun> = Vec::new();
    let box_fill = Paint::Color {
        light: 0xEFF6_FFFF,
        dark: 0x1E29_3BFF,
    };
    let box_stroke = Paint::Color {
        light: 0x2563_EBFF,
        dark: 0x60A5_FAFF,
    };
    let edge_stroke = Paint::Color {
        light: 0x6474_8BFF,
        dark: 0x94A3_B8FF,
    };

    if let Some(edges) = diag["edges"].as_array() {
        for e in edges {
            if let Some(d) = e["d"].as_str() {
                let nums: Vec<f32> = d
                    .split_whitespace()
                    .filter_map(|tok| tok.parse::<f32>().ok())
                    .collect();
                if nums.len() >= 4 {
                    vec_nodes.push(Node {
                        parent: None,
                        transform: None,
                        opacity: 1.0,
                        shape: Some(Shape {
                            geometry: Geometry::Path(vec![
                                Seg::Move(nums[0], nums[1]),
                                Seg::Line(nums[2], nums[3]),
                            ]),
                            fill: Paint::None,
                            fill_opacity: 1.0,
                            even_odd: false,
                            stroke: edge_stroke,
                            stroke_opacity: 1.0,
                            width: 1.5,
                            cap: Cap::Round,
                            join: Join::Round,
                            miter: 4.0,
                            dashes: Vec::new(),
                            dash_offset: 0.0,
                        }),
                    });
                }
            }
        }
    }

    if let Some(dnodes) = diag["nodes"].as_array() {
        for (i, n) in dnodes.iter().enumerate() {
            let x = n["x"].as_f64().unwrap_or(0.0) as f32;
            let y = n["y"].as_f64().unwrap_or(0.0) as f32;
            let w = n["w"].as_f64().unwrap_or(160.0) as f32;
            let h = n["h"].as_f64().unwrap_or(42.0) as f32;
            vec_nodes.push(Node {
                parent: None,
                transform: None,
                opacity: 1.0,
                shape: Some(Shape {
                    geometry: Geometry::Path(vec![
                        Seg::Move(x, y),
                        Seg::Line(x + w, y),
                        Seg::Line(x + w, y + h),
                        Seg::Line(x, y + h),
                        Seg::Close,
                    ]),
                    fill: box_fill,
                    fill_opacity: 1.0,
                    even_odd: false,
                    stroke: box_stroke,
                    stroke_opacity: 1.0,
                    width: 1.5,
                    cap: Cap::Round,
                    join: Join::Round,
                    miter: 4.0,
                    dashes: Vec::new(),
                    dash_offset: 0.0,
                }),
            });
            let text = labels.get(i).copied().unwrap_or("Node").to_owned();
            runs.push(DiagramLabelRun {
                x,
                y,
                width: w,
                height: h,
                text,
            });
        }
    }

    let record = Record {
        view_box: Some([0.0, 0.0, diag_w, diag_h]),
        align: Align::Fit(1, 1),
        slice: false,
        label: Some("SDUI Architecture Pipeline".into()),
        nodes: vec_nodes,
        rows: Vec::new(),
    };
    let diag_wire = try_encode(&record).ok()?;
    let diag_spec = encode_diagram_labels(diag_w, diag_h, &runs).ok()?;

    let nodes = vec![
        WireNode {
            parent: u16::MAX,
            kind: NodeKind::Column,
            template_id: 0,
            style_rule: 0,
            attrs: Vec::new(),
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Text,
            template_id: 1,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 0,
                expr: FormulaExpr::Lit(ScalarValue::Str(
                    "Monthly Amortization Formula (2D Unicode MathBox AST)".into(),
                )),
            }],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Math,
            template_id: 2,
            style_rule: 0,
            attrs: vec![NodeAttr::MathAst(math_bytes)],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Text,
            template_id: 3,
            style_rule: 0,
            attrs: vec![NodeAttr::TextSink {
                sink: 0,
                expr: FormulaExpr::Lit(ScalarValue::Str(
                    "SDUI Architecture Pipeline (SDV1 Box-Drawing Flowchart)".into(),
                )),
            }],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::Diagram,
            template_id: 4,
            style_rule: 0,
            attrs: vec![
                NodeAttr::VectorScene(diag_wire),
                NodeAttr::DiagramSpec(diag_spec),
            ],
            action: NodeAction::None,
        },
        WireNode {
            parent: 0,
            kind: NodeKind::PreviewCard,
            template_id: 5,
            style_rule: 0,
            attrs: vec![
                NodeAttr::TextSink {
                    sink: 1,
                    expr: FormulaExpr::Lit(ScalarValue::Str(
                        "Orbital Double-Pendulum (Tier 2b Jailed Sandbox)".into(),
                    )),
                },
                NodeAttr::TextSink {
                    sink: 2,
                    expr: FormulaExpr::Lit(ScalarValue::Str(format!("{base_url}/artifacts"))),
                },
            ],
            action: NodeAction::None,
        },
    ];
    let frame = Frame::Skeleton {
        skeleton_id: 0x5354_454D,
        version: 1,
        cells: Vec::new(),
        tables: Vec::new(),
        calcs: Vec::new(),
        series: Vec::new(),
        nodes,
        style_ir: Vec::new(),
    };
    Some(encode_frame(Profile::Sandboxed, &frame))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut base_url =
        std::env::var("EXACT_SDUI_URL").unwrap_or_else(|_| "http://127.0.0.1:8787".to_owned());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--url" {
            if let Some(u) = args.next() {
                base_url = u;
            }
        }
    }
    let mut app = DemoTuiApp::connect(&base_url)?;
    #[cfg(unix)]
    exact_sdui_tui::run_tui_app(&mut app)?;
    Ok(())
}
