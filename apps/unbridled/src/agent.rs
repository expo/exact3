//! Background agent loop (minimal `bash` tool + editable `transcript.json`)
//! and concurrent forked `/btw` side-question runner.

use crate::config::{Effort, Settings};
use crate::ibex_tool::{IbexCallContext, IbexRunner, StateStore, DEFAULT_IBEX_TIMEOUT_MS};
use crate::openrouter::{
    bash_tool_schema, ibex_tool_schema, ChatRequest, KeyUsageInfo, LlmBackend, ModelInfo,
    StreamDelta,
};
use crate::preview::CompiledPreview;
use crate::sdui::{lower_doc, AskRequest, AskResponse, RenderedSurface, UB_SCHEMA_VERSION};
use crate::session::{build_btw_system_prompt, build_system_prompt, SessionStats, TranscriptStore};
use crate::tools::{run_bash, tail_preview};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// One-shot host-to-agent channel waking a paused `ui.ask` tool call.
#[derive(Clone)]
pub struct AskResponder {
    slot: Arc<(Mutex<Option<AskResponse>>, Condvar)>,
}

impl std::fmt::Debug for AskResponder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AskResponder(..)")
    }
}

impl AskResponder {
    pub fn pair() -> (Self, Self) {
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        (Self { slot: slot.clone() }, Self { slot })
    }

    pub fn resolve(&self, response: AskResponse) {
        let (lock, cvar) = &*self.slot;
        let mut guard = lock.lock().unwrap();
        if guard.is_none() {
            *guard = Some(response);
            cvar.notify_all();
        }
    }

    pub fn wait_or_cancel(&self, cancel: &Arc<AtomicBool>, id: &str) -> AskResponse {
        let (lock, cvar) = &*self.slot;
        let mut guard = lock.lock().unwrap();
        loop {
            if let Some(resp) = guard.take() {
                return resp;
            }
            if cancel.load(Ordering::Relaxed) {
                return AskResponse {
                    ub: UB_SCHEMA_VERSION,
                    id: id.to_string(),
                    status: "cancelled".into(),
                    values: Default::default(),
                    reason: Some("turn interrupted".into()),
                };
            }
            let (next, _) = cvar.wait_timeout(guard, Duration::from_millis(40)).unwrap();
            guard = next;
        }
    }
}

#[derive(Clone, Debug)]
pub enum AgentEvent {
    TurnPhase(String),
    AssistantStart {
        entry_id: String,
        model: String,
    },
    AssistantTextDelta {
        entry_id: String,
        delta: String,
    },
    AssistantReasoningChars {
        entry_id: String,
        chars: usize,
    },
    AssistantDone {
        entry_id: String,
        text: String,
        reasoning_chars: usize,
        cancelled: bool,
    },
    ToolStart {
        entry_id: String,
        command: String,
        description: String,
    },
    ToolProgress {
        entry_id: String,
        preview: String,
        elapsed_s: f64,
    },
    ToolDone {
        entry_id: String,
        output: String,
        exit_code: i32,
        timed_out: bool,
        cancelled: bool,
        elapsed_s: f64,
    },
    ContextEdited {
        old_count: usize,
        new_count: usize,
    },
    StatsUpdated {
        stats: SessionStats,
        transcript_len: usize,
    },
    TurnFinished {
        cancelled: bool,
        error: Option<String>,
    },
    // Concurrent `/btw` side-question events (never touch main transcript)
    BtwStart {
        id: u64,
        question: String,
        model: String,
    },
    BtwTextDelta {
        id: u64,
        delta: String,
    },
    BtwDone {
        id: u64,
        text: String,
        error: Option<String>,
    },
    // Dynamic UI events emitted by `ibex` tool calls
    SduiPanelUpdated(RenderedSurface),
    SduiEntryPushed {
        title: String,
        blocks: Vec<crate::Block>,
    },
    PreviewUpdated(Option<CompiledPreview>),
    AskStarted {
        request: AskRequest,
        responder: AskResponder,
    },
    AskCleared,
    // Background OpenRouter metadata
    ModelsLoaded(Vec<ModelInfo>),
    KeyUsageLoaded(Result<KeyUsageInfo, String>),
}

/// Shared event queue woken via an atomic dirty flag checked by `CallHandler::poll_changed`.
#[derive(Clone, Default)]
pub struct EventBus {
    queue: Arc<Mutex<VecDeque<AgentEvent>>>,
    dirty: Arc<AtomicBool>,
}

impl EventBus {
    pub fn push(&self, ev: AgentEvent) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(ev);
        }
        self.dirty.store(true, Ordering::Release);
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn drain(&self) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if let Ok(mut q) = self.queue.lock() {
            while let Some(ev) = q.pop_front() {
                out.push(ev);
            }
        }
        out
    }
}

pub struct TurnContext {
    pub backend: Arc<dyn LlmBackend>,
    pub api_key: String,
    pub model: String,
    pub model_prompt_price: f64,
    pub model_completion_price: f64,
    pub effort: Effort,
    pub cwd: PathBuf,
    pub settings: Settings,
    pub goal: String,
    pub transcript: Arc<Mutex<TranscriptStore>>,
    pub state_store: Arc<Mutex<StateStore>>,
    pub interactive: bool,
    pub stats: SessionStats,
    pub cancel: Arc<AtomicBool>,
    pub next_entry_id: Arc<Mutex<u64>>,
    pub queued_user_messages: Arc<Mutex<VecDeque<String>>>,
    pub bus: EventBus,
}

fn alloc_entry_id(counter: &Arc<Mutex<u64>>) -> String {
    let mut g = counter.lock().unwrap();
    *g += 1;
    g.to_string()
}

/// Spawn the agent loop on a background thread.
pub fn spawn_agent_turn(ctx: TurnContext) {
    std::thread::spawn(move || {
        let _ = run_agent_turn(ctx);
    });
}

/// Synchronous agent loop (also callable directly for headless `-p` mode).
pub fn run_agent_turn(mut ctx: TurnContext) -> Result<String, String> {
    let mut final_reply = String::new();
    let mut ibex_runner = IbexRunner::default();

    loop {
        if ctx.cancel.load(Ordering::Relaxed) {
            ctx.bus.push(AgentEvent::TurnFinished {
                cancelled: true,
                error: None,
            });
            return Ok(final_reply);
        }

        // 1. Check if the model edited `transcript.json` on disk; reload if so.
        let (messages_snapshot, transcript_path) = {
            let mut store = ctx.transcript.lock().unwrap();
            match store.reload_if_modified() {
                Ok(Some((old_c, new_c))) => {
                    ctx.bus.push(AgentEvent::ContextEdited {
                        old_count: old_c,
                        new_count: new_c,
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    ctx.bus.push(AgentEvent::TurnFinished {
                        cancelled: false,
                        error: Some(err.clone()),
                    });
                    return Err(err);
                }
            }
            (store.messages.clone(), store.transcript_path_display())
        };

        // 2. Build system prompt + editable transcript messages.
        let state_path = ctx.state_store.lock().unwrap().state_path_display();
        let sys = build_system_prompt(
            &ctx.cwd.display().to_string(),
            &transcript_path,
            &state_path,
            ctx.settings.bash_timeout_s,
            &ctx.goal,
        );
        let mut full_messages = Vec::with_capacity(messages_snapshot.len() + 1);
        full_messages.push(json!({ "role": "system", "content": sys }));
        full_messages.extend(messages_snapshot);

        let entry_id = alloc_entry_id(&ctx.next_entry_id);
        ctx.bus.push(AgentEvent::TurnPhase("thinking".into()));
        ctx.bus.push(AgentEvent::AssistantStart {
            entry_id: entry_id.clone(),
            model: ctx.model.clone(),
        });

        let req = ChatRequest {
            api_key: ctx.api_key.clone(),
            model: ctx.model.clone(),
            effort: ctx.effort,
            messages: full_messages,
            tools: Some(vec![ibex_tool_schema(), bash_tool_schema()]),
        };

        let mut reasoning_chars = 0usize;
        let mut streaming_text_started = false;
        let bus_ref = ctx.bus.clone();
        let eid_ref = entry_id.clone();

        let completion =
            match ctx
                .backend
                .stream_chat(&req, &ctx.cancel, &mut |delta| match delta {
                    StreamDelta::Reasoning(r) => {
                        reasoning_chars += r.chars().count();
                        bus_ref.push(AgentEvent::AssistantReasoningChars {
                            entry_id: eid_ref.clone(),
                            chars: reasoning_chars,
                        });
                    }
                    StreamDelta::Text(t) => {
                        if !streaming_text_started {
                            streaming_text_started = true;
                            bus_ref.push(AgentEvent::TurnPhase("responding".into()));
                        }
                        bus_ref.push(AgentEvent::AssistantTextDelta {
                            entry_id: eid_ref.clone(),
                            delta: t,
                        });
                    }
                    StreamDelta::ToolCallStart { name } => {
                        bus_ref.push(AgentEvent::TurnPhase(format!("calling {name}")));
                    }
                }) {
                Ok(c) => c,
                Err(err) => {
                    ctx.bus.push(AgentEvent::AssistantDone {
                        entry_id,
                        text: String::new(),
                        reasoning_chars,
                        cancelled: false,
                    });
                    ctx.bus.push(AgentEvent::TurnFinished {
                        cancelled: false,
                        error: Some(err.clone()),
                    });
                    return Err(err);
                }
            };

        ctx.stats.record_usage(
            &completion.usage,
            ctx.model_prompt_price,
            ctx.model_completion_price,
        );

        ctx.bus.push(AgentEvent::AssistantDone {
            entry_id,
            text: completion.text.clone(),
            reasoning_chars,
            cancelled: completion.cancelled,
        });

        if !completion.text.is_empty() {
            final_reply = completion.text.clone();
        }

        // Persist assistant message into transcript.
        {
            let mut store = ctx.transcript.lock().unwrap();
            if !completion.text.is_empty() || !completion.tool_calls.is_empty() {
                store.push_assistant(&completion.text, &completion.tool_calls);
            }
            let _ = store.save();
            ctx.bus.push(AgentEvent::StatsUpdated {
                stats: ctx.stats.clone(),
                transcript_len: store.messages.len(),
            });
        }

        if completion.cancelled {
            ctx.bus.push(AgentEvent::TurnFinished {
                cancelled: true,
                error: None,
            });
            return Ok(final_reply);
        }

        // 3. No tool calls => end of turn (unless user queued a follow-up message!).
        if completion.tool_calls.is_empty() {
            let next_queued = ctx.queued_user_messages.lock().unwrap().pop_front();
            let telemetry = ctx.stats.telemetry_line();
            {
                let mut store = ctx.transcript.lock().unwrap();
                if let Some(msg) = next_queued {
                    store.push_harness_note(&format!("{telemetry}\n{msg}"));
                    let _ = store.save();
                    continue;
                } else {
                    store.push_harness_note(&telemetry);
                    let _ = store.save();
                }
            }
            ctx.bus.push(AgentEvent::TurnFinished {
                cancelled: false,
                error: None,
            });
            return Ok(final_reply);
        }

        // 4. Execute each tool call (`ibex` or `bash`).
        for tc in &completion.tool_calls {
            if ctx.cancel.load(Ordering::Relaxed) {
                break;
            }
            let tool_entry_id = alloc_entry_id(&ctx.next_entry_id);
            if tc.name == "ibex" {
                let (model_reply, display_out, ok, elapsed_s) =
                    execute_ibex_tool(&ctx, &mut ibex_runner, &tool_entry_id, &tc.arguments);
                ctx.bus.push(AgentEvent::ToolDone {
                    entry_id: tool_entry_id,
                    output: display_out,
                    exit_code: if ok { 0 } else { 1 },
                    timed_out: false,
                    cancelled: ctx.cancel.load(Ordering::Relaxed),
                    elapsed_s,
                });
                let mut store = ctx.transcript.lock().unwrap();
                store.push_tool_result(&tc.id, &model_reply);
                let _ = store.save();
                continue;
            }
            if tc.name != "bash" {
                let err_msg = format!(
                    "Unknown tool `{}`; available tools are `ibex` and `bash`.",
                    tc.name
                );
                ctx.bus.push(AgentEvent::ToolStart {
                    entry_id: tool_entry_id.clone(),
                    command: tc.name.clone(),
                    description: format!("Unsupported tool {}", tc.name),
                });
                ctx.bus.push(AgentEvent::ToolDone {
                    entry_id: tool_entry_id,
                    output: err_msg.clone(),
                    exit_code: 1,
                    timed_out: false,
                    cancelled: false,
                    elapsed_s: 0.0,
                });
                let mut store = ctx.transcript.lock().unwrap();
                store.push_tool_result(&tc.id, &err_msg);
                let _ = store.save();
                continue;
            }

            let args: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
            let command = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let first_line = command.lines().next().unwrap_or("").trim();
                    if first_line.len() > 64 {
                        format!("{}…", &first_line[..64])
                    } else {
                        first_line.to_string()
                    }
                });
            let timeout_s = args
                .get("timeout_s")
                .and_then(Value::as_u64)
                .filter(|&t| t > 0)
                .unwrap_or(ctx.settings.bash_timeout_s);

            ctx.bus
                .push(AgentEvent::TurnPhase(format!("running: {description}")));
            ctx.bus.push(AgentEvent::ToolStart {
                entry_id: tool_entry_id.clone(),
                command: command.clone(),
                description,
            });

            let bus_prog = ctx.bus.clone();
            let eid_prog = tool_entry_id.clone();
            let res = run_bash(
                &command,
                &ctx.cwd,
                Duration::from_secs(timeout_s),
                ctx.settings.max_tool_output_bytes,
                &ctx.cancel,
                |preview, elapsed_s| {
                    bus_prog.push(AgentEvent::ToolProgress {
                        entry_id: eid_prog.clone(),
                        preview: preview.to_string(),
                        elapsed_s,
                    });
                },
            );

            let formatted_for_model = res.format_for_model();
            let display_output = if ctx.settings.show_tool_output
                || res.exit_code != 0
                || res.timed_out
                || res.cancelled
            {
                res.output.clone()
            } else {
                tail_preview(&res.output, 6)
            };

            ctx.bus.push(AgentEvent::ToolDone {
                entry_id: tool_entry_id,
                output: display_output,
                exit_code: res.exit_code,
                timed_out: res.timed_out,
                cancelled: res.cancelled,
                elapsed_s: res.elapsed_s,
            });

            let mut store = ctx.transcript.lock().unwrap();
            // Reload first in case the bash command itself edited transcript.json!
            match store.reload_if_modified() {
                Ok(Some((old_c, new_c))) => {
                    ctx.bus.push(AgentEvent::ContextEdited {
                        old_count: old_c,
                        new_count: new_c,
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    ctx.bus.push(AgentEvent::TurnFinished {
                        cancelled: false,
                        error: Some(err.clone()),
                    });
                    return Err(err);
                }
            }
            store.push_tool_result(&tc.id, &formatted_for_model);
            let _ = store.save();
        }

        // Deliver any queued user message alongside the harness telemetry line before the next step.
        let telemetry = ctx.stats.telemetry_line();
        let queued = ctx.queued_user_messages.lock().unwrap().pop_front();
        {
            let mut store = ctx.transcript.lock().unwrap();
            if let Some(msg) = queued {
                store.push_harness_note(&format!("{telemetry}\n{msg}"));
            } else {
                store.push_harness_note(&telemetry);
            }
            let _ = store.save();
            ctx.bus.push(AgentEvent::StatsUpdated {
                stats: ctx.stats.clone(),
                transcript_len: store.messages.len(),
            });
        }
    }
}

fn execute_ibex_tool(
    ctx: &TurnContext,
    runner: &mut IbexRunner,
    entry_id: &str,
    raw_args: &str,
) -> (String, String, bool, f64) {
    let args: Value = serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
    let code = args
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Run ibex3 script".to_string());
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_IBEX_TIMEOUT_MS);

    let title = format!("ibex: {description}");
    ctx.bus
        .push(AgentEvent::TurnPhase(format!("ibex: {description}")));
    ctx.bus.push(AgentEvent::ToolStart {
        entry_id: entry_id.to_string(),
        command: code.clone(),
        description: title,
    });

    if code.trim().is_empty() {
        let msg =
            json!({ "ok": false, "error": "ibex tool requires non-empty `code`" }).to_string();
        return (msg, "error: empty `code`".into(), false, 0.0);
    }

    let snapshot_store = {
        let mut guard = ctx.state_store.lock().unwrap();
        if let Err(err) = guard.reload_if_modified() {
            let msg = json!({ "ok": false, "error": err }).to_string();
            return (msg, format!("state.json error: {err}"), false, 0.0);
        }
        guard.clone()
    };
    let lib_names = snapshot_store.list_modules();
    let expected_rev = snapshot_store.rev;
    let call_ctx = IbexCallContext {
        cwd: &ctx.cwd,
        goal: &ctx.goal,
        state_rev: expected_rev,
        state_data: &snapshot_store.data,
        lib_names: &lib_names,
        store: &snapshot_store,
    };

    let outcome = match runner.run(&code, &call_ctx, timeout_ms, &ctx.cancel) {
        Ok(o) => o,
        Err(err) => {
            let msg = json!({ "ok": false, "error": err }).to_string();
            return (msg, err, false, 0.0);
        }
    };

    let mut warnings: Vec<String> = Vec::new();

    // 1. Commit staged state mutations atomically against expected_rev.
    let state_rev = {
        let mut guard = ctx.state_store.lock().unwrap();
        match guard.commit_ops(expected_rev, &outcome.state_ops) {
            Ok(rev) => rev,
            Err(err) => {
                let msg = json!({ "ok": false, "error": err }).to_string();
                return (msg, err, false, outcome.elapsed_s);
            }
        }
    };

    // 2. Commit staged reusable session modules (`./lib/<name>.ts`).
    let lib_changes = {
        let guard = ctx.state_store.lock().unwrap();
        match guard.commit_lib_ops(&outcome.lib_ops) {
            Ok(ch) => ch,
            Err(err) => {
                let msg = json!({ "ok": false, "error": err, "state_rev": state_rev }).to_string();
                return (msg, err, false, outcome.elapsed_s);
            }
        }
    };

    // 3. Apply SDUI panel & entry renders.
    let mut sdui_applied = 0usize;
    for doc in &outcome.sdui_ops {
        match lower_doc(doc) {
            Ok(surface) => {
                sdui_applied += 1;
                if doc.placement == "entry" {
                    let blocks = surface.to_blocks();
                    ctx.bus.push(AgentEvent::SduiEntryPushed {
                        title: surface.title.clone(),
                        blocks,
                    });
                } else {
                    ctx.bus.push(AgentEvent::SduiPanelUpdated(surface));
                }
            }
            Err(err) => warnings.push(format!("sdui: {err}")),
        }
    }

    // 4. Validate and mount sandboxed `.contract` preview off the UI thread.
    let mut preview_reply: Option<Value> = None;
    if let Some(req) = &outcome.preview {
        if req.close {
            ctx.bus.push(AgentEvent::PreviewUpdated(None));
            preview_reply = Some(json!({ "status": "closed" }));
        } else {
            match CompiledPreview::compile_and_validate(req) {
                Ok(compiled) => {
                    let info = json!({
                        "status": "mounted",
                        "title": compiled.title,
                        "cols": compiled.cols,
                        "rows": compiled.rows,
                        "lines": compiled.initial_lines,
                    });
                    ctx.bus.push(AgentEvent::PreviewUpdated(Some(compiled)));
                    preview_reply = Some(info);
                }
                Err(err) => {
                    warnings.push(format!("preview: {err}"));
                    preview_reply = Some(json!({
                        "status": "error",
                        "error": err,
                    }));
                }
            }
        }
    }

    // 5. Pause logical tool call cleanly (VM already exited!) for interactive `ui.ask`.
    let mut ask_reply: Option<AskResponse> = None;
    if let Some(ask_req) = &outcome.ask {
        match ask_req.validate() {
            Err(err) => {
                warnings.push(format!("ask: {err}"));
                ask_reply = Some(AskResponse {
                    ub: UB_SCHEMA_VERSION,
                    id: ask_req.id.clone(),
                    status: "unavailable".into(),
                    values: Default::default(),
                    reason: Some(err),
                });
            }
            Ok(()) if !ctx.interactive => {
                ask_reply = Some(AskResponse {
                    ub: UB_SCHEMA_VERSION,
                    id: ask_req.id.clone(),
                    status: "unavailable".into(),
                    values: Default::default(),
                    reason: Some("interactive UI unavailable in headless mode".into()),
                });
            }
            Ok(()) => {
                let (tx, rx) = AskResponder::pair();
                ctx.bus
                    .push(AgentEvent::TurnPhase("waiting for user input".into()));
                ctx.bus.push(AgentEvent::AskStarted {
                    request: ask_req.clone(),
                    responder: tx,
                });
                let resp = rx.wait_or_cancel(&ctx.cancel, &ask_req.id);
                ctx.bus.push(AgentEvent::AskCleared);
                ask_reply = Some(resp);
            }
        }
    }

    let mut payload = json!({
        "ok": true,
        "value": outcome.value,
        "console": outcome.console,
        "state_rev": state_rev,
        "timing_ms": {
            "compile": (outcome.compile_ms * 10.0).round() / 10.0,
            "exec": (outcome.exec_ms * 10.0).round() / 10.0,
        },
    });
    if !lib_changes.is_empty() {
        payload["lib_changes"] = json!(lib_changes);
    }
    if sdui_applied > 0 {
        payload["sdui_applied"] = json!(sdui_applied);
    }
    if let Some(p) = preview_reply {
        payload["preview"] = p;
    }
    if let Some(a) = &ask_reply {
        payload["ask"] = serde_json::to_value(a).unwrap_or(Value::Null);
    }
    if !warnings.is_empty() {
        payload["warnings"] = json!(warnings);
    }

    let mut summary_lines = Vec::new();
    for line in &outcome.console {
        summary_lines.push(line.clone());
    }
    if !outcome.value.is_null() {
        let rendered = serde_json::to_string(&outcome.value).unwrap_or_default();
        summary_lines.push(format!("=> {rendered}"));
    }
    if !lib_changes.is_empty() {
        summary_lines.push(lib_changes.join(", "));
    }
    if let Some(a) = &ask_reply {
        summary_lines.push(format!("ask `{}` -> {}", a.id, a.status));
    }
    for w in &warnings {
        summary_lines.push(format!("warn: {w}"));
    }
    let display = if summary_lines.is_empty() {
        format!(
            "ok (compile {:.1}ms · exec {:.1}ms · state rev {state_rev})",
            outcome.compile_ms, outcome.exec_ms
        )
    } else {
        tail_preview(&summary_lines.join("\n"), 8)
    };
    let model_text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    (model_text, display, true, outcome.elapsed_s)
}

/// Spawn a concurrent forked `/btw` side question.
///
/// Snapshots the current transcript + goal without mutating `transcript.json` and
/// without interrupting an active main agent turn.
#[allow(clippy::too_many_arguments)]
pub fn spawn_btw(
    id: u64,
    backend: Arc<dyn LlmBackend>,
    api_key: String,
    model: String,
    effort: Effort,
    cwd: PathBuf,
    goal: String,
    transcript_snapshot: Vec<Value>,
    question: String,
    cancel: Arc<AtomicBool>,
    bus: EventBus,
) {
    std::thread::spawn(move || {
        bus.push(AgentEvent::BtwStart {
            id,
            question: question.clone(),
            model: model.clone(),
        });

        let sys = build_btw_system_prompt(&cwd.display().to_string(), &goal);
        let mut messages = Vec::with_capacity(transcript_snapshot.len() + 2);
        messages.push(json!({ "role": "system", "content": sys }));
        // Filter out dangling incomplete assistant tool_calls if forked mid-tool-execution
        // so OpenRouter/upstream providers never reject an unmatched tool_call_id!
        messages.extend(sanitize_fork_snapshot(&transcript_snapshot));
        messages.push(json!({ "role": "user", "content": question }));

        let req = ChatRequest {
            api_key,
            model,
            effort,
            messages,
            tools: None, // read-only side question: no tools!
        };

        let bus_delta = bus.clone();
        match backend.stream_chat(&req, &cancel, &mut |delta| {
            if let StreamDelta::Text(t) = delta {
                bus_delta.push(AgentEvent::BtwTextDelta { id, delta: t });
            }
        }) {
            Ok(c) => {
                bus.push(AgentEvent::BtwDone {
                    id,
                    text: c.text,
                    error: if c.cancelled {
                        Some("Cancelled".into())
                    } else {
                        None
                    },
                });
            }
            Err(err) => {
                bus.push(AgentEvent::BtwDone {
                    id,
                    text: String::new(),
                    error: Some(err),
                });
            }
        }
    });
}

/// Ensure a forked transcript snapshot has no trailing assistant `tool_calls` message
/// lacking its corresponding `tool` result messages (which happens when `/btw` is
/// invoked while the main agent is in the middle of running `bash`!).
pub fn sanitize_fork_snapshot(messages: &[Value]) -> Vec<Value> {
    let mut out = messages.to_vec();
    while let Some(last) = out.last() {
        let role = last.get("role").and_then(Value::as_str).unwrap_or("");
        let has_tool_calls = last
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if role == "assistant" && has_tool_calls {
            out.pop();
        } else {
            break;
        }
    }
    out
}
