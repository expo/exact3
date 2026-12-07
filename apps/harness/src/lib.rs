//! Coding-agent harness data module over `CoreEngine`'s `CallHandler` and `exact3/markdown`
//! (LLP 1211 D7, P11).
//!
//! Inline mode bounds the mounted transcript to `INLINE_ENTRIES` and retires settled
//! entries synchronously whenever `exactSurface("terminal").printed` advances (zero timers).

pub mod keys;

/// Build-time generated product links for `apps/harness/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

use exact_markdown::Segment;
use exact_plan::{Items, Value};
use exact_terminal::CallHandler;
use keys::Keys;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Maximum mounted inline transcript entries before scrollback retirement advances.
pub const INLINE_ENTRIES: usize = 32;

/// Path to `apps/harness/terminal.contract`.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: String,
    pub kind: String,
    pub lang: String,
    pub body: String,
}

#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub busy: bool,
    pub title: String,
    pub status: String,
    pub model: String,
    pub link: String,
    pub image: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default)]
pub struct Approval {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub available: bool,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub config_dir: Option<PathBuf>,
    pub cwd: String,
}

impl Default for Options {
    fn default() -> Self {
        let cwd = std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| ".".into());
        Self {
            config_dir: keys::default_dir(),
            cwd,
        }
    }
}

impl Options {
    pub fn offline(dir: Option<PathBuf>) -> Self {
        Self {
            config_dir: dir,
            cwd: "/workspace".into(),
        }
    }
}

struct PendingTool {
    approval_id: String,
    tool: String,
    command: String,
    entry_id: String,
    turn_model: String,
}

struct SessionState {
    model: String,
    provider: String,
    cwd: String,
    busy: bool,
    phase: String,
    tokens_in: usize,
    tokens_out: usize,
    entries: Vec<Entry>,
    approval: Approval,
    pending_tool: Option<PendingTool>,
    always_allowed: Vec<String>,
    toast: String,
    models: Vec<ModelChoice>,
    retired: usize,
    queued: VecDeque<String>,
    epoch: usize,
    next_id: u64,
    next_file: u64,
    keys: Keys,
    last_action_seq: i64,
    last_printed: String,
}

impl SessionState {
    fn new(options: Options) -> Self {
        let keys = Keys::load(options.config_dir);
        let mut s = Self {
            model: "mock".into(),
            provider: "mock".into(),
            cwd: options.cwd,
            busy: false,
            phase: "idle".into(),
            tokens_in: 0,
            tokens_out: 0,
            entries: Vec::new(),
            approval: Approval::default(),
            pending_tool: None,
            always_allowed: Vec::new(),
            toast: String::new(),
            models: Vec::new(),
            retired: 0,
            queued: VecDeque::new(),
            epoch: 1,
            next_id: 0,
            next_file: 0,
            keys,
            last_action_seq: 0,
            last_printed: String::new(),
        };
        s.refresh_models();
        s.push_banner();
        s
    }

    fn alloc_id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    fn push_entry(&mut self, mut entry: Entry) -> String {
        if entry.id.is_empty() {
            entry.id = self.alloc_id();
        }
        let id = entry.id.clone();
        self.entries.push(entry);
        id
    }

    fn push_banner(&mut self) {
        let title = format!("**Exact Harness** · `{}` · `{}`", self.model, self.cwd);
        self.push_entry(Entry {
            kind: "banner".into(),
            busy: false,
            blocks: vec![Block {
                id: "b0".into(),
                kind: "text".into(),
                lang: String::new(),
                body: title,
            }],
            ..Entry::default()
        });
    }

    fn refresh_models(&mut self) {
        let has_or = self.keys.has("OPENROUTER_API_KEY");
        let has_ant = self.keys.has("ANTHROPIC_API_KEY");
        let has_oai = self.keys.has("OPENAI_API_KEY");
        self.models = vec![
            ModelChoice {
                id: "mock".into(),
                label: "Mock Agent (offline)".into(),
                provider: "mock".into(),
                available: true,
            },
            ModelChoice {
                id: "mock-fast".into(),
                label: "Mock Fast (offline)".into(),
                provider: "mock".into(),
                available: true,
            },
            ModelChoice {
                id: "anthropic/default".into(),
                label: "Anthropic Default".into(),
                provider: "anthropic".into(),
                available: has_ant || has_or,
            },
            ModelChoice {
                id: "openai/default".into(),
                label: "OpenAI Default".into(),
                provider: "openai".into(),
                available: has_oai || has_or,
            },
        ];
    }

    fn retire_through(&mut self, printed_id: &str) {
        if printed_id.is_empty() || printed_id == self.last_printed {
            return;
        }
        self.last_printed = printed_id.to_string();
        if let Some(pos) = self.entries.iter().position(|e| e.id == printed_id) {
            let cut = pos + 1;
            if self.entries[..cut].iter().all(|e| !e.busy) {
                self.entries.drain(..cut);
                self.retired += cut;
            }
        }
    }

    fn handle_action(&mut self, kind: &str, a1: &str, a2: &str) {
        self.toast.clear();
        match kind {
            "submit" => self.submit(a1),
            "approve" => self.approve(a1, a2),
            "setModel" => self.set_model(a1),
            "setKey" => self.set_key(a1, a2),
            "interrupt" => self.interrupt(),
            _ => {}
        }
    }

    fn submit(&mut self, raw: &str) {
        let text = keys::scrub(raw.trim(), &self.keys.secrets());
        if text.is_empty() {
            return;
        }
        if let Some(cmd_body) = text.strip_prefix('/') {
            let mut parts = cmd_body.splitn(2, char::is_whitespace);
            let cmd = parts.next().unwrap_or("");
            let rest = parts.next().map(str::trim).unwrap_or("");
            self.run_command(cmd, rest);
            return;
        }
        if self.busy {
            self.queued.push_back(text);
            return;
        }
        self.start_turn(text);
    }

    fn run_command(&mut self, cmd: &str, rest: &str) {
        match cmd {
            "help" => {
                let md = "**Commands**\n\n- `/help` — show commands\n- `/model` — switch model (`Ctrl+O`)\n- `/key` — configure provider API key (mode `0600`)\n- `/clear` — start a fresh transcript\n- `/stress N` — emit `N` settled entries into scrollback\n- `/diff` — coloured diff preview\n- `/ascii` — ASCII art banner\n- `/unicode` — wide & emoji glyphs\n- `/image` — render inline PNG\n- `/quit` — exit";
                self.push_notice_md(md);
            }
            "clear" => {
                if self.busy {
                    self.toast = "Can't clear while a turn runs — Esc to interrupt".into();
                    return;
                }
                self.entries.clear();
                self.epoch += 1;
                self.last_printed.clear();
                self.push_banner();
            }
            "stress" => {
                let n = rest.parse::<usize>().unwrap_or(40).min(2000);
                for i in 1..=n {
                    self.push_entry(Entry {
                        kind: "notice".into(),
                        busy: false,
                        blocks: vec![Block {
                            id: "b0".into(),
                            kind: "text".into(),
                            lang: String::new(),
                            body: format!(
                                "stress line {i:04} — settled entry for scrollback retirement"
                            ),
                        }],
                        ..Entry::default()
                    });
                }
            }
            "diff" => {
                self.push_entry(Entry {
                    kind: "notice".into(),
                    busy: false,
                    blocks: vec![
                        Block {
                            id: "b0".into(),
                            kind: "text".into(),
                            lang: String::new(),
                            body: "**diff** `src/main.rs`".into(),
                        },
                        Block {
                            id: "b1".into(),
                            kind: "diff_del".into(),
                            lang: String::new(),
                            body: "-    let mode = Mode::Fullscreen;".into(),
                        },
                        Block {
                            id: "b2".into(),
                            kind: "diff_add".into(),
                            lang: String::new(),
                            body: "+    let mode = Mode::Inline;".into(),
                        },
                    ],
                    ..Entry::default()
                });
            }
            "ascii" => {
                self.push_entry(Entry {
                    kind: "notice".into(),
                    busy: false,
                    blocks: vec![Block {
                        id: "b0".into(),
                        kind: "code".into(),
                        lang: String::new(),
                        body: " _____                 _   _____\n| ____|_  ____ _  ___| |_|___ /\n|  _| \\ \\/ / _` |/ __| __| |_ \\\n| |___ >  < (_| | (__| |_ ___) |\n|_____/_/\\_\\__,_|\\___|\\__|____/"
                            .into(),
                    }],
                    ..Entry::default()
                });
            }
            "unicode" => {
                self.push_entry(Entry {
                    kind: "notice".into(),
                    busy: false,
                    blocks: vec![Block {
                        id: "b0".into(),
                        kind: "text".into(),
                        lang: String::new(),
                        body: "Wide CJK: 東京・京都 · Combining: e\u{0301} · Emoji: 🚀✨🧪".into(),
                    }],
                    ..Entry::default()
                });
            }
            "image" => {
                self.next_file += 1;
                let path = std::env::temp_dir().join(format!(
                    "exact3-harness-{}-{}.png",
                    std::process::id(),
                    self.next_file
                ));
                if let Err(e) = write_demo_png(&path, 32, 16) {
                    self.push_error(&format!("image error: {e}"));
                    return;
                }
                self.push_entry(Entry {
                    kind: "image".into(),
                    busy: false,
                    title: format!("image: {}", path.display()),
                    image: path.to_string_lossy().into_owned(),
                    ..Entry::default()
                });
            }
            "model" if !rest.is_empty() => self.set_model(rest),
            other => self.push_error(&format!("Unknown command /{other} — try /help")),
        }
    }

    fn start_turn(&mut self, prompt: String) {
        // Snapshot the model at turn start so mid-turn model switches preserve attribution.
        let turn_model = self.model.clone();
        self.tokens_in += prompt.len().max(1) * 2;
        self.push_entry(Entry {
            kind: "user".into(),
            busy: false,
            blocks: vec![Block {
                id: "b0".into(),
                kind: "text".into(),
                lang: String::new(),
                body: prompt.clone(),
            }],
            ..Entry::default()
        });

        let lower = prompt.to_ascii_lowercase();
        if lower.contains("run ") || lower.contains("bash") || lower.contains("approve") {
            let cmd = if let Some(rest) = prompt.strip_prefix("run ") {
                rest.trim().to_string()
            } else {
                "echo verified".to_string()
            };
            let tool_name = "Bash".to_string();
            let entry_id = self.push_entry(Entry {
                kind: "tool".into(),
                busy: true,
                title: format!("Bash({cmd})"),
                status: "waiting".into(),
                model: turn_model.clone(),
                blocks: vec![Block {
                    id: "b0".into(),
                    kind: "text".into(),
                    lang: String::new(),
                    body: "waiting for approval".into(),
                }],
                ..Entry::default()
            });
            if self.always_allowed.contains(&tool_name) {
                self.finish_tool(&entry_id, &cmd, &turn_model, true);
                return;
            }
            let approval_id = format!("appr-{}", self.alloc_id());
            self.busy = true;
            self.phase = "Waiting for approval".into();
            self.approval = Approval {
                id: approval_id.clone(),
                tool: tool_name.clone(),
                summary: format!("Allow {tool_name} to run?"),
                detail: format!("$ {cmd}"),
            };
            self.pending_tool = Some(PendingTool {
                approval_id,
                tool: tool_name,
                command: cmd,
                entry_id,
                turn_model,
            });
            return;
        }

        // Standard Markdown reply rendered through `exact3/markdown`.
        let reply_md = format!(
            "Answered `{prompt}` on **{turn_model}**.\n\n```rust\nfn main() {{\n    println!(\"ok\");\n}}\n```"
        );
        self.tokens_out += reply_md.len() * 2;
        self.push_entry(Entry {
            kind: "assistant".into(),
            busy: false,
            model: turn_model,
            blocks: markdown_to_blocks(&reply_md),
            ..Entry::default()
        });
    }

    fn approve(&mut self, id: &str, choice: &str) {
        let Some(pending) = self.pending_tool.take() else {
            return;
        };
        if pending.approval_id != id {
            self.pending_tool = Some(pending);
            return;
        }
        self.approval = Approval::default();
        self.busy = false;
        self.phase = "idle".into();
        if choice == "always" && !self.always_allowed.contains(&pending.tool) {
            self.always_allowed.push(pending.tool.clone());
        }
        let approved = choice == "yes" || choice == "always";
        self.finish_tool(
            &pending.entry_id,
            &pending.command,
            &pending.turn_model,
            approved,
        );
        self.pump_queue();
    }

    fn finish_tool(&mut self, entry_id: &str, cmd: &str, turn_model: &str, approved: bool) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == entry_id) {
            entry.busy = false;
            entry.status = if approved { "ok" } else { "denied" }.into();
            entry.blocks = vec![Block {
                id: "b0".into(),
                kind: "text".into(),
                lang: String::new(),
                body: if approved {
                    format!("ran `{cmd}` (exit 0)")
                } else {
                    "denied by user".into()
                },
            }];
        }
        let summary = if approved {
            format!("Completed `Bash({cmd})` on **{turn_model}**.")
        } else {
            format!("Skipped `Bash({cmd})` on **{turn_model}**.")
        };
        self.tokens_out += summary.len() * 2;
        self.push_entry(Entry {
            kind: "assistant".into(),
            busy: false,
            model: turn_model.to_string(),
            blocks: markdown_to_blocks(&summary),
            ..Entry::default()
        });
    }

    fn interrupt(&mut self) {
        if let Some(pending) = self.pending_tool.take() {
            self.finish_tool(
                &pending.entry_id,
                &pending.command,
                &pending.turn_model,
                false,
            );
        }
        self.approval = Approval::default();
        self.busy = false;
        self.phase = "idle".into();
        self.queued.clear();
        self.toast = "Interrupted".into();
    }

    fn pump_queue(&mut self) {
        if !self.busy {
            if let Some(next) = self.queued.pop_front() {
                self.start_turn(next);
            }
        }
    }

    fn set_model(&mut self, id: &str) {
        if let Some(m) = self.models.iter().find(|m| m.id == id && m.available) {
            self.model = m.id.clone();
            self.provider = m.provider.clone();
            self.toast = format!("Switched model to {}", m.label);
        } else {
            self.toast = format!("Model `{id}` is unavailable");
        }
    }

    fn set_key(&mut self, provider: &str, value: &str) {
        let Some(var) = keys::var_for(provider) else {
            self.toast = format!("Unknown provider `{provider}`");
            return;
        };
        match self.keys.set(var, value) {
            Ok(()) => {
                self.refresh_models();
                self.toast = if value.is_empty() {
                    format!("Cleared {var}")
                } else {
                    format!("Saved {var} (mode 0600)")
                };
            }
            Err(err) => self.toast = err,
        }
    }

    fn push_notice_md(&mut self, md: &str) {
        self.push_entry(Entry {
            kind: "notice".into(),
            busy: false,
            blocks: markdown_to_blocks(md),
            ..Entry::default()
        });
    }

    fn push_error(&mut self, msg: &str) {
        self.push_entry(Entry {
            kind: "error".into(),
            busy: false,
            blocks: vec![Block {
                id: "b0".into(),
                kind: "text".into(),
                lang: String::new(),
                body: msg.to_string(),
            }],
            ..Entry::default()
        });
    }

    fn to_value(&self, inline: bool) -> Value {
        let slice = if inline && self.entries.len() > INLINE_ENTRIES {
            &self.entries[..INLINE_ENTRIES]
        } else {
            &self.entries[..]
        };
        let entries: Vec<Value> = slice
            .iter()
            .map(|e| {
                let blocks: Vec<Value> = e
                    .blocks
                    .iter()
                    .map(|b| {
                        Value::Record(Items::from(vec![
                            Value::str(&b.id),
                            Value::str(&b.kind),
                            Value::str(&b.lang),
                            Value::str(&b.body),
                        ]))
                    })
                    .collect();
                Value::Record(Items::from(vec![
                    Value::str(&e.id),
                    Value::str(&e.kind),
                    Value::Bool(e.busy),
                    Value::str(&e.title),
                    Value::str(&e.status),
                    Value::str(&e.model),
                    Value::str(&e.link),
                    Value::str(&e.image),
                    Value::List(Items::from(blocks)),
                ]))
            })
            .collect();

        let approval = Value::Record(Items::from(vec![
            Value::str(&self.approval.id),
            Value::str(&self.approval.tool),
            Value::str(&self.approval.summary),
            Value::str(&self.approval.detail),
        ]));

        let models: Vec<Value> = self
            .models
            .iter()
            .map(|m| {
                Value::Record(Items::from(vec![
                    Value::str(&m.id),
                    Value::str(&m.label),
                    Value::str(&m.provider),
                    Value::Bool(m.available),
                ]))
            })
            .collect();

        let queued: Vec<Value> = self.queued.iter().map(|q| Value::str(q)).collect();

        Value::Record(Items::from(vec![
            Value::str(&self.model),
            Value::str(&self.provider),
            Value::str(&self.cwd),
            Value::Bool(self.busy),
            Value::str(&self.phase),
            Value::Number(self.tokens_in as f64),
            Value::Number(self.tokens_out as f64),
            Value::List(Items::from(entries)),
            approval,
            Value::str(&self.toast),
            Value::List(Items::from(models)),
            Value::Number(self.retired as f64),
            Value::List(Items::from(queued)),
            Value::Number(self.epoch as f64),
        ]))
    }
}

/// Convert Markdown source into closed-variant `Block`s using `exact3/markdown` (P11).
pub fn markdown_to_blocks(md: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut push = |kind: &str, lang: &str, body: &str| {
        let id = format!("b{}", out.len());
        out.push(Block {
            id,
            kind: kind.to_string(),
            lang: lang.to_string(),
            body: body.to_string(),
        });
    };
    for seg in exact_markdown::segments(md, 0) {
        match seg {
            Segment::Table { rows } => {
                let formatted = rows
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| exact_markdown::plain(c))
                            .collect::<Vec<_>>()
                            .join(" │ ")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                push("text", "", &formatted);
            }
            Segment::Image { caption, src } => {
                push("text", "", &format!("[image: {caption} ({src})]"));
            }
            Segment::Video { caption, src } => {
                push("text", "", &format!("[video: {caption} ({src})]"));
            }
            Segment::Embed { caption, embed } => {
                push("text", "", &format!("[embed: {caption} ({})]", embed.url));
            }
            Segment::Text(raw) => {
                let mut text_buf = String::new();
                let mut code_buf = String::new();
                let mut in_fence = false;
                let mut fence_lang = String::new();
                for line in raw.lines() {
                    let trimmed = line.trim_start();
                    if let Some(rest) = trimmed.strip_prefix("```") {
                        if in_fence {
                            push("code", &fence_lang, code_buf.trim_end_matches('\n'));
                            code_buf.clear();
                            fence_lang.clear();
                            in_fence = false;
                        } else {
                            let t = text_buf.trim();
                            if !t.is_empty() {
                                push("text", "", t);
                            }
                            text_buf.clear();
                            fence_lang = rest.trim().to_string();
                            in_fence = true;
                        }
                    } else if in_fence {
                        code_buf.push_str(line);
                        code_buf.push('\n');
                    } else {
                        text_buf.push_str(line);
                        text_buf.push('\n');
                    }
                }
                if in_fence && !code_buf.is_empty() {
                    push("code", &fence_lang, code_buf.trim_end_matches('\n'));
                } else {
                    let t = text_buf.trim();
                    if !t.is_empty() {
                        push("text", "", t);
                    }
                }
            }
            Segment::Fence { lang, body, .. } => {
                push("code", lang, body.trim_end_matches('\n'));
            }
            Segment::Widget { kind, body, .. } => {
                push("code", kind, body.trim_end_matches('\n'));
            }
        }
    }
    drop(push);
    if out.is_empty() {
        out.push(Block {
            id: "b0".into(),
            kind: "text".into(),
            lang: String::new(),
            body: String::new(),
        });
    }
    out
}

fn write_demo_png(path: &std::path::Path, w: u32, h: u32) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            rgb.push(((x * 255) / w.max(1)) as u8);
            rgb.push(((y * 255) / h.max(1)) as u8);
            rgb.push(160);
        }
    }
    writer.write_image_data(&rgb).map_err(|e| e.to_string())
}

/// Shared harness `CallHandler` answering `session(...)` over `CoreEngine`.
#[derive(Clone)]
pub struct HarnessData {
    inner: Arc<Mutex<SessionState>>,
    dirty: Arc<AtomicBool>,
}

impl Default for HarnessData {
    fn default() -> Self {
        Self::new(Options::default())
    }
}

impl HarnessData {
    pub fn new(options: Options) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SessionState::new(options))),
            dirty: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Push a settled external notice (e.g. from a background worker) and flag wake.
    pub fn push_background_notice(&self, text: &str) {
        let mut s = self.inner.lock().unwrap();
        s.push_notice_md(text);
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn retired_count(&self) -> usize {
        self.inner.lock().unwrap().retired
    }

    pub fn entry_count(&self) -> usize {
        self.inner.lock().unwrap().entries.len()
    }

    pub fn active_model(&self) -> String {
        self.inner.lock().unwrap().model.clone()
    }

    pub fn entry_models(&self) -> Vec<(String, String)> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|e| !e.model.is_empty())
            .map(|e| (e.kind.clone(), e.model.clone()))
            .collect()
    }
}

impl CallHandler for HarnessData {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "session" => {
                let mode = args.first().and_then(Value::as_str).unwrap_or("inline");
                let printed = args.get(1).and_then(Value::as_str).unwrap_or("");
                let action_seq = args
                    .get(3)
                    .and_then(|v| match v {
                        Value::Number(n) => Some(*n as i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                let kind = args.get(4).and_then(Value::as_str).unwrap_or("");
                let a1 = args.get(5).and_then(Value::as_str).unwrap_or("");
                let a2 = args.get(6).and_then(Value::as_str).unwrap_or("");

                let mut s = self.inner.lock().unwrap();
                s.retire_through(printed);
                if action_seq > s.last_action_seq {
                    s.last_action_seq = action_seq;
                    s.handle_action(kind, a1, a2);
                }
                Ok(s.to_value(mode != "fullscreen"))
            }
            other => Err(format!("unknown harness source `{other}`")),
        }
    }

    fn poll_changed(&mut self) -> bool {
        self.dirty.swap(false, Ordering::SeqCst)
    }
}
