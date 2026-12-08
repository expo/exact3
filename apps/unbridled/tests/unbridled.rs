//! End-to-end `vt100` and unit test suite for `unbridled`:
//! - Inline scrollback boot & retirement
//! - Slash commands: /model, /effort, /btw, /usage, /settings, /goal, /new, /help
//! - Core loop: real `bash` tool execution + model-editable `transcript.json`
//! - Concurrent forked `/btw` while main agent is actively running (no interruption, no transcript pollution)
//! - OpenRouter SSE parser

use exact_terminal::{CallHandler, Mode, Vt};
use serde_json::{json, Value};
use std::io::Cursor;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use unbridled::openrouter::{
    parse_sse_stream, ChatCompletion, ChatRequest, KeyUsageInfo, LlmBackend, ModelInfo,
    StreamDelta, ToolCall, Usage,
};
use unbridled::{terminal_contract_path, terminal_links, Options, UnbridledData};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "unbridled-test-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn submit_prompt(host: &mut terminal_links::TerminalHost<UnbridledData, ()>, text: &str) {
    let prompt = host
        .find_by_test_id("prompt")
        .expect("prompt input mounted");
    host.set_field_text(prompt, text.to_string())
        .expect("type prompt");
    let send = host.find_by_test_id("btn-send").expect("btn-send mounted");
    host.press_node(send).expect("press send");
}

fn pump_until(
    host: &mut terminal_links::TerminalHost<UnbridledData, ()>,
    vt: &mut Vt,
    timeout: Duration,
    mut pred: impl FnMut(&Vt) -> bool,
) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if host.calls_mut().poll_changed() {
            let _ = host.bump_seq();
        }
        vt.render(host);
        if pred(vt) {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out waiting for condition");
}

#[derive(Default)]
struct ScriptedBackend {
    requests: Mutex<Vec<ChatRequest>>,
    btw_requests: Mutex<Vec<ChatRequest>>,
    main_step: AtomicUsize,
    /// Optional barrier for blocking the main agent mid-turn while `/btw` runs.
    gate: Option<Arc<(Mutex<bool>, Condvar)>>,
    /// Mode selector for scripted responses.
    script: String,
}

impl ScriptedBackend {
    fn new(script: &str) -> Arc<Self> {
        Arc::new(Self {
            script: script.to_string(),
            ..Default::default()
        })
    }

    fn with_gate(script: &str, gate: Arc<(Mutex<bool>, Condvar)>) -> Arc<Self> {
        Arc::new(Self {
            script: script.to_string(),
            gate: Some(gate),
            ..Default::default()
        })
    }
}

impl LlmBackend for ScriptedBackend {
    fn stream_chat(
        &self,
        req: &ChatRequest,
        _cancel: &Arc<AtomicBool>,
        on_delta: &mut dyn FnMut(StreamDelta),
    ) -> Result<ChatCompletion, String> {
        // Distinguish forked `/btw` calls (`tools.is_none()`) from main agent calls (`tools.is_some()`).
        if req.tools.is_none() {
            self.btw_requests.lock().unwrap().push(req.clone());
            let answer = "Side answer: forked without interrupting or polluting transcript.";
            on_delta(StreamDelta::Text(answer.to_string()));
            return Ok(ChatCompletion {
                text: answer.to_string(),
                reasoning: String::new(),
                tool_calls: Vec::new(),
                usage: Usage {
                    prompt_tokens: 100,
                    cached_tokens: 50,
                    completion_tokens: 15,
                    cost_usd: Some(0.001),
                },
                cancelled: false,
            });
        }

        self.requests.lock().unwrap().push(req.clone());
        let step = self.main_step.fetch_add(1, Ordering::SeqCst);

        match self.script.as_str() {
            "bash_and_edit_transcript" => {
                if step == 0 {
                    // Step 0: run bash to inspect cwd and edit transcript.json on disk!
                    let sys_prompt = req.messages[0]["content"].as_str().unwrap_or("");
                    // Extract transcript path between backticks in `stored at `<path>``
                    let path = sys_prompt
                        .split("stored at `")
                        .nth(1)
                        .and_then(|s| s.split('`').next())
                        .expect("transcript path in system prompt");
                    let cmd = format!(
                        "echo 'hello-from-bash' && python3 -c \"import json; p='{path}'; d=json.load(open(p)); d['messages'].append({{'role':'user','content':'[self-note added by model]'}}); json.dump(d, open(p,'w'))\""
                    );
                    on_delta(StreamDelta::ToolCallStart {
                        name: "bash".into(),
                    });
                    Ok(ChatCompletion {
                        text: "Checking the directory and pruning my context.".into(),
                        reasoning: "let us run bash".into(),
                        tool_calls: vec![ToolCall {
                            id: "call_1".into(),
                            name: "bash".into(),
                            arguments: json!({
                                "command": cmd,
                                "description": "Run echo and edit transcript.json"
                            })
                            .to_string(),
                        }],
                        usage: Usage {
                            prompt_tokens: 500,
                            cached_tokens: 100,
                            completion_tokens: 40,
                            cost_usd: Some(0.01),
                        },
                        cancelled: false,
                    })
                } else {
                    let reply = "All done! Bash output verified and edited transcript loaded.";
                    on_delta(StreamDelta::Text(reply.to_string()));
                    Ok(ChatCompletion {
                        text: reply.to_string(),
                        reasoning: String::new(),
                        tool_calls: Vec::new(),
                        usage: Usage {
                            prompt_tokens: 600,
                            cached_tokens: 400,
                            completion_tokens: 20,
                            cost_usd: Some(0.005),
                        },
                        cancelled: false,
                    })
                }
            }
            "gated_main_turn" => {
                // Block main agent until test releases the gate, proving `/btw` finishes concurrently.
                if let Some(gate) = &self.gate {
                    let (lock, cvar) = &**gate;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = cvar.wait(released).unwrap();
                    }
                }
                let reply = "Main turn finished after gate release.";
                on_delta(StreamDelta::Text(reply.to_string()));
                Ok(ChatCompletion {
                    text: reply.to_string(),
                    reasoning: String::new(),
                    tool_calls: Vec::new(),
                    usage: Usage {
                        prompt_tokens: 200,
                        cached_tokens: 0,
                        completion_tokens: 12,
                        cost_usd: Some(0.002),
                    },
                    cancelled: false,
                })
            }
            "ibex_state_and_modules" => {
                if step == 0 {
                    let code = r#"
import { metric, barChart } from "@ub/ui";
console.log("computing cache plan");
state.set("baseline_ms", 42);
state.set("candidates", ["slab", "arena"]);
lib.save("scoring", `
export function score(ms: number): number {
  return Math.round(1000 / ms);
}
`);
ui.panel("Cache Tradeoffs", [
  metric("Baseline", "42ms", { tone: "info" }),
  barChart("Latency", [
    { label: "slab", value: 12, tone: "success" },
    { label: "arena", value: 28, tone: "warn" },
  ], { unit: "ms" }),
]);
return { saved: true, rev: state.rev };
"#;
                    Ok(ChatCompletion {
                        text: "Computing tradeoffs on ibex3.".into(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_ibex_1".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": code,
                                "description": "Compute tradeoffs, save module, and render panel"
                            })
                            .to_string(),
                        }],
                        usage: Usage {
                            prompt_tokens: 300,
                            cached_tokens: 0,
                            completion_tokens: 40,
                            cost_usd: Some(0.004),
                        },
                        cancelled: false,
                    })
                } else if step == 1 {
                    let code = r#"
import { score } from "./lib/scoring";
import { badge } from "@ub/ui";
const ms = state.get("baseline_ms", 0);
const computed = score(ms);
state.set("computed_score", computed);
ui.entry("Scorecard", [badge(`score=${computed}`, "success")]);
return { ms, computed, libs: lib.list(), rev: state.rev };
"#;
                    Ok(ChatCompletion {
                        text: String::new(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_ibex_2".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": code,
                                "description": "Import ./lib/scoring and read durable state"
                            })
                            .to_string(),
                        }],
                        usage: Usage {
                            prompt_tokens: 420,
                            cached_tokens: 200,
                            completion_tokens: 30,
                            cost_usd: Some(0.003),
                        },
                        cancelled: false,
                    })
                } else {
                    let reply = "Ibex state and module pipeline complete.";
                    on_delta(StreamDelta::Text(reply.to_string()));
                    Ok(ChatCompletion {
                        text: reply.to_string(),
                        reasoning: String::new(),
                        tool_calls: Vec::new(),
                        usage: Usage {
                            prompt_tokens: 500,
                            cached_tokens: 350,
                            completion_tokens: 15,
                            cost_usd: Some(0.002),
                        },
                        cancelled: false,
                    })
                }
            }
            "ibex_interactive_ask" => {
                if step == 0 {
                    let code = r#"
import { form, fieldText, fieldSelect, fieldCheckbox } from "@ub/ui";
ui.ask(form("design", "Architecture Preferences", [
  fieldText("name", "Proposal Name", { placeholder: "e.g. cache-v2", required: true }),
  fieldSelect("mode", "Priority", ["fast", "safe"], { defaultValue: "fast" }),
  fieldCheckbox("strict", "Strict deterministic replay", false),
], { description: "Pick your exact3 cache constraints." }));
return "asked";
"#;
                    Ok(ChatCompletion {
                        text: "Asking for architecture preferences.".into(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_ask_1".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": code,
                                "description": "Ask user for architecture preferences"
                            })
                            .to_string(),
                        }],
                        usage: Usage::default(),
                        cancelled: false,
                    })
                } else {
                    let reply = "Recorded your form answers.";
                    on_delta(StreamDelta::Text(reply.to_string()));
                    Ok(ChatCompletion {
                        text: reply.to_string(),
                        reasoning: String::new(),
                        tool_calls: Vec::new(),
                        usage: Usage::default(),
                        cancelled: false,
                    })
                }
            }
            "ibex_contract_preview" => {
                if step == 0 {
                    let code = r#"
ui.preview({
  title: "Counter Prototype",
  width: 50,
  height: 7,
  contract: `component PreviewCounter
  state count = 0
  action inc
    count = count + 1
  view
    column width="100%" padding="0 1ch"
      text \`Prototype Count: \${count}\`
      button press=inc testId="inc"
        text "[+1]"
`
});
return "mounted";
"#;
                    Ok(ChatCompletion {
                        text: "Mounting live .contract prototype.".into(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_prev_1".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": code,
                                "description": "Mount live counter .contract preview"
                            })
                            .to_string(),
                        }],
                        usage: Usage::default(),
                        cancelled: false,
                    })
                } else if step == 1 {
                    let code = r#"
ui.preview({
  title: "Broken Prototype",
  contract: "component Broken\n  view\n    unknown_widget_xyz \"nope\"\n"
});
return "attempted-broken";
"#;
                    Ok(ChatCompletion {
                        text: String::new(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_prev_2".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": code,
                                "description": "Attempt invalid .contract preview"
                            })
                            .to_string(),
                        }],
                        usage: Usage::default(),
                        cancelled: false,
                    })
                } else {
                    let reply = "Preview lifecycle verified.";
                    on_delta(StreamDelta::Text(reply.to_string()));
                    Ok(ChatCompletion {
                        text: reply.to_string(),
                        reasoning: String::new(),
                        tool_calls: Vec::new(),
                        usage: Usage::default(),
                        cancelled: false,
                    })
                }
            }
            "ibex_fault_recovery" => {
                if step == 0 {
                    Ok(ChatCompletion {
                        text: String::new(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_fault_1".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": "state.set(\"dirty\", true); while (true) {}",
                                "description": "Trigger runaway timeout",
                                "timeout_ms": 150
                            })
                            .to_string(),
                        }],
                        usage: Usage::default(),
                        cancelled: false,
                    })
                } else if step == 1 {
                    Ok(ChatCompletion {
                        text: String::new(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolCall {
                            id: "call_fault_2".into(),
                            name: "ibex".into(),
                            arguments: json!({
                                "code": "state.set(\"clean\", 99); return { hadDirty: state.has(\"dirty\"), clean: state.get(\"clean\") };",
                                "description": "Verify recovery and clean state"
                            })
                            .to_string(),
                        }],
                        usage: Usage::default(),
                        cancelled: false,
                    })
                } else {
                    let reply = "Recovered cleanly after containment fault.";
                    on_delta(StreamDelta::Text(reply.to_string()));
                    Ok(ChatCompletion {
                        text: reply.to_string(),
                        reasoning: String::new(),
                        tool_calls: Vec::new(),
                        usage: Usage::default(),
                        cancelled: false,
                    })
                }
            }
            _ => {
                let reply = "Simple mock reply.";
                on_delta(StreamDelta::Text(reply.to_string()));
                Ok(ChatCompletion {
                    text: reply.to_string(),
                    reasoning: String::new(),
                    tool_calls: Vec::new(),
                    usage: Usage {
                        prompt_tokens: 120,
                        cached_tokens: 0,
                        completion_tokens: 10,
                        cost_usd: Some(0.001),
                    },
                    cancelled: false,
                })
            }
        }
    }

    fn fetch_models(&self, _api_key: Option<&str>) -> Result<Vec<ModelInfo>, String> {
        Ok(vec![ModelInfo {
            id: "test/frontier-model".into(),
            name: "Test Frontier Model".into(),
            context_length: 1_048_576,
            prompt_price_per_m: 2.0,
            completion_price_per_m: 10.0,
        }])
    }

    fn fetch_key_usage(&self, _api_key: &str) -> Result<KeyUsageInfo, String> {
        Ok(KeyUsageInfo {
            label: "test-key".into(),
            usage_usd: 1.25,
            limit_usd: Some(25.0),
            remaining_usd: Some(23.75),
            is_free_tier: false,
        })
    }
}

#[test]
fn slash_commands_settings_goal_model_effort_and_usage() {
    let dir = temp_dir("commands");
    let backend = ScriptedBackend::new("simple");
    let opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 24)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    assert!(vt.text(true).contains("unbridled"), "banner rendered");
    assert!(data.retired_count() >= 1, "banner retired into scrollback");

    // 1. /settings: save OpenRouter key (0600) and verify secret never leaks to screen.
    submit_prompt(&mut host, "/settings");
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Settings (OpenRouter only)"),
        "settings dialog opened:\n{}",
        vt.text(false)
    );
    let key_input = host
        .find_by_test_id("settings-key-input")
        .expect("key input");
    host.set_field_text(key_input, "sk-or-v1-supersecretkey123456".into())
        .unwrap();
    let save_btn = host.find_by_test_id("settings-key-save").expect("save btn");
    host.press_node(save_btn).unwrap();
    host.handle_key(exact_terminal::Key::Named("Escape"))
        .unwrap();
    vt.render(&mut host);

    let keys_path = dir.join("keys");
    let keys_text = std::fs::read_to_string(&keys_path).expect("keys file created");
    assert!(keys_text.contains("OPENROUTER_API_KEY=sk-or-v1-supersecretkey123456"));
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(&keys_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        !vt.text(true).contains("supersecretkey123456"),
        "secret key must never appear on screen"
    );

    // 2. /model <slug> and /effort <level>
    submit_prompt(&mut host, "/model test/frontier-model");
    vt.render(&mut host);
    assert_eq!(data.model(), "test/frontier-model");

    submit_prompt(&mut host, "/effort high");
    vt.render(&mut host);
    assert_eq!(data.effort(), "high");

    // 3. /goal pins persistent objective in live tail
    submit_prompt(&mut host, "/goal Ship rock-solid TUI");
    vt.render(&mut host);
    assert_eq!(data.goal(), "Ship rock-solid TUI");
    assert!(
        vt.text(false).contains("Goal: Ship rock-solid TUI"),
        "goal pinned in live tail:\n{}",
        vt.text(false)
    );

    // 4. /usage shows session usage + OpenRouter key balance
    submit_prompt(&mut host, "/usage");
    pump_until(&mut host, &mut vt, Duration::from_secs(3), |vt| {
        vt.text(true).contains("test-key")
    });
    let all = vt.text(true);
    assert!(all.contains("Session usage"), "usage summary:\n{all}");
    assert!(
        all.contains("23.75"),
        "OpenRouter remaining balance:\n{all}"
    );

    // 5. /goal clear
    submit_prompt(&mut host, "/goal clear");
    vt.render(&mut host);
    assert_eq!(data.goal(), "");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bash_loop_and_model_editable_transcript() {
    let dir = temp_dir("bash-edit");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let backend = ScriptedBackend::new("bash_and_edit_transcript");
    let mut opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());
    opts.goal = "Always verify bash output".into();

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 24)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "Please run bash and edit your transcript.");
    pump_until(&mut host, &mut vt, Duration::from_secs(5), |vt| {
        !data.is_busy() && vt.text(true).contains("All done!")
    });

    let all = vt.text(true);
    assert!(all.contains("hello-from-bash"), "bash output shown:\n{all}");
    assert!(
        all.contains("Model edited"),
        "detected model edit to transcript.json:\n{all}"
    );

    // Verify 2nd LLM call actually received the model's self-edited note AND the persistent <goal>!
    let reqs = backend.requests.lock().unwrap();
    assert_eq!(
        reqs.len(),
        2,
        "expected 2 LLM steps (tool call + final reply)"
    );
    let sys0 = reqs[0].messages[0]["content"].as_str().unwrap();
    assert!(sys0.contains("<goal>\nAlways verify bash output\n</goal>"));
    let second_contains_self_note = reqs[1].messages.iter().any(|m| {
        m.get("content")
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("[self-note added by model]"))
    });
    assert!(
        second_contains_self_note,
        "2nd request must include model's on-disk edit to transcript.json"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_forked_btw_does_not_interrupt_or_pollute_transcript() {
    let dir = temp_dir("btw");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let backend = ScriptedBackend::with_gate("gated_main_turn", gate.clone());
    let mut opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());
    opts.goal = "Refactor parser".into();

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 24)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    // Start a long-running main turn (blocked on gate).
    submit_prompt(&mut host, "Start a long main task");
    vt.render(&mut host);
    assert!(data.is_busy(), "main agent turn should be busy");
    let transcript_len_before_btw = data.transcript_len();

    // While main agent is busy, ask a `/btw` side question!
    submit_prompt(&mut host, "/btw what is our active goal?");
    pump_until(&mut host, &mut vt, Duration::from_secs(3), |_vt| {
        data.btw_active() && !data.btw_busy()
    });

    // Main turn is STILL running uninterrupted!
    assert!(data.is_busy(), "main agent must NOT be interrupted by /btw");
    // Transcript was NOT polluted by `/btw`!
    assert_eq!(
        data.transcript_len(),
        transcript_len_before_btw,
        "/btw must not mutate transcript.json"
    );
    // Ephemeral `/btw` panel rendered on screen!
    let screen = vt.text(false);
    assert!(
        screen.contains("Side answer: forked without interrupting"),
        "btw answer displayed:\n{screen}"
    );
    // `/btw` request received forked conversation context + goal, and NO tools!
    {
        let btw_reqs = backend.btw_requests.lock().unwrap();
        assert_eq!(btw_reqs.len(), 1);
        assert!(
            btw_reqs[0].tools.is_none(),
            "/btw must be read-only (no tools)"
        );
        let sys = btw_reqs[0].messages[0]["content"].as_str().unwrap();
        assert!(sys.contains("Refactor parser"), "btw sees active goal");
        let saw_main_user = btw_reqs[0].messages.iter().any(|m| {
            m.get("content")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("Start a long main task"))
        });
        assert!(saw_main_user, "btw sees forked main conversation snapshot");
    }

    // Release gate so main turn finishes cleanly.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    pump_until(&mut host, &mut vt, Duration::from_secs(3), |vt| {
        !data.is_busy() && vt.text(true).contains("Main turn finished")
    });

    // Double-check `transcript.json` on disk has ZERO trace of `/btw`!
    let raw_transcript = std::fs::read_to_string(data.transcript_path().unwrap()).unwrap();
    assert!(
        !raw_transcript.contains("what is our active goal")
            && !raw_transcript.contains("Side answer"),
        "transcript.json must remain completely free of /btw content:\n{raw_transcript}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn openrouter_sse_parser_handles_reasoning_text_tools_and_usage() {
    let sse = "\
: OPENROUTER PROCESSING\n\
data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 1 \"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_abc\",\"type\":\"function\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\\\"command\\\":\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"ls\\\",\\\"description\\\":\\\"List files\\\"}\"}}]}}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1200,\"completion_tokens\":85,\"cost\":0.0042,\"prompt_tokens_details\":{\"cached_tokens\":800}}}\n\n\
data: [DONE]\n";

    let cancel = Arc::new(AtomicBool::new(false));
    let mut text_chunks = Vec::new();
    let res = parse_sse_stream(Cursor::new(sse.as_bytes()), &cancel, &mut |d| {
        if let StreamDelta::Text(t) = d {
            text_chunks.push(t);
        }
    })
    .expect("parse SSE");

    assert_eq!(res.text, "Hello world");
    assert_eq!(res.reasoning, "step 1 ");
    assert_eq!(text_chunks, vec!["Hello ", "world"]);
    assert_eq!(res.tool_calls.len(), 1);
    assert_eq!(res.tool_calls[0].id, "call_abc");
    assert_eq!(res.tool_calls[0].name, "bash");
    assert_eq!(
        res.tool_calls[0].arguments,
        "{\"command\":\"ls\",\"description\":\"List files\"}"
    );
    assert_eq!(res.usage.prompt_tokens, 1200);
    assert_eq!(res.usage.cached_tokens, 800);
    assert_eq!(res.usage.completion_tokens, 85);
    assert_eq!(res.usage.cost_usd, Some(0.0042));
}

#[test]
fn ibex_compute_durable_state_sdui_and_session_modules() {
    let dir = temp_dir("ibex-state");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let backend = ScriptedBackend::new("ibex_state_and_modules");
    let opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 28)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "Run ibex compute and render SDUI panel.");
    pump_until(&mut host, &mut vt, Duration::from_secs(10), |vt| {
        !data.is_busy()
            && vt
                .text(true)
                .contains("Ibex state and module pipeline complete.")
    });

    // Durable state persisted across disposable realms and on disk.
    assert_eq!(data.state_rev(), 2);
    assert_eq!(data.state_value("baseline_ms"), Some(json!(42)));
    assert_eq!(data.state_value("computed_score"), Some(json!(24)));
    let raw_state = std::fs::read_to_string(data.state_path().unwrap()).unwrap();
    assert!(raw_state.contains("\"computed_score\": 24"));

    // Live pinned SDUI panel and inline SDUI card rendered cleanly.
    assert!(data.sdui_active(), "live SDUI panel mounted");
    let screen = vt.text(false);
    assert!(
        screen.contains("Cache Tradeoffs") && screen.contains("Latency"),
        "SDUI panel visible on screen:\n{screen}"
    );
    assert!(
        vt.text(true).contains("[score=24]"),
        "inline SDUI entry rendered:\n{}",
        vt.text(true)
    );

    // Dismissing SDUI panel via host button clears it cleanly.
    let dismiss = host
        .find_by_test_id("btn-dismiss-sdui")
        .expect("dismiss sdui btn");
    host.press_node(dismiss).unwrap();
    vt.render(&mut host);
    assert!(!data.sdui_active(), "SDUI panel dismissed");

    // Verify tool result delivered console output and imported module calculation to LLM.
    let reqs = backend.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    let tool_msgs: Vec<&str> = reqs[2]
        .messages
        .iter()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .filter_map(|m| m.get("content").and_then(Value::as_str))
        .collect();
    assert!(
        tool_msgs.iter().any(|s| s.contains("computing cache plan")),
        "console.log captured in tool reply: {tool_msgs:?}"
    );
    assert!(
        tool_msgs.iter().any(|s| s.contains("\"computed\": 24")),
        "imported ./lib/scoring output returned to LLM: {tool_msgs:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ibex_interactive_ask_form_pauses_validates_and_returns_typed_values() {
    let dir = temp_dir("ibex-ask");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let backend = ScriptedBackend::new("ibex_interactive_ask");
    let opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 28)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "Ask me for cache design preferences.");
    pump_until(&mut host, &mut vt, Duration::from_secs(10), |vt| {
        data.ask_active() && vt.text(false).contains("Architecture Preferences")
    });
    assert!(data.is_busy(), "agent turn pauses while waiting for form");

    // Submitting with empty required field shows validation error and keeps form mounted.
    let submit_btn = host.find_by_test_id("ask-submit").expect("ask submit btn");
    host.press_node(submit_btn).unwrap();
    vt.render(&mut host);
    assert!(
        data.ask_active(),
        "form remains open after validation failure"
    );
    assert!(
        vt.text(false).contains("is required"),
        "validation error shown:\n{}",
        vt.text(false)
    );

    // Fill text field, pick select option, toggle checkbox, and submit!
    let name_field = host
        .find_by_test_id("ask-field-name")
        .expect("name field mounted");
    host.set_field_text(name_field, "cache-v2".into()).unwrap();
    let safe_opt = host
        .find_by_test_id("ask-opt-mode-safe")
        .expect("safe option mounted");
    host.press_node(safe_opt).unwrap();
    let strict_toggle = host
        .find_by_test_id("ask-toggle-strict")
        .expect("strict toggle mounted");
    host.press_node(strict_toggle).unwrap();
    vt.render(&mut host);

    let submit_btn = host.find_by_test_id("ask-submit").expect("ask submit btn");
    host.press_node(submit_btn).unwrap();

    pump_until(&mut host, &mut vt, Duration::from_secs(10), |vt| {
        !data.is_busy() && vt.text(true).contains("Recorded your form answers.")
    });
    assert!(!data.ask_active(), "ask panel cleared after submission");

    let reqs = backend.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let tool_msg = reqs[1]
        .messages
        .iter()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
        .and_then(|m| m.get("content").and_then(Value::as_str))
        .expect("tool reply present");
    let parsed: Value = serde_json::from_str(tool_msg).expect("valid JSON tool reply");
    assert_eq!(parsed["ask"]["status"], "submitted");
    assert_eq!(parsed["ask"]["values"]["name"], "cache-v2");
    assert_eq!(parsed["ask"]["values"]["mode"], "safe");
    assert_eq!(parsed["ask"]["values"]["strict"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ibex_sandboxed_contract_preview_mounts_interacts_and_retains_last_good() {
    let dir = temp_dir("ibex-preview");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let backend = ScriptedBackend::new("ibex_contract_preview");
    let opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 30)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "Prototype a counter in .contract.");
    pump_until(&mut host, &mut vt, Duration::from_secs(10), |vt| {
        !data.is_busy() && vt.text(true).contains("Preview lifecycle verified.")
    });

    // Step 0 mounted Counter Prototype; Step 1 failed validation and MUST retain Counter Prototype!
    assert!(
        data.preview_active(),
        "last good preview retained after error"
    );
    let screen = vt.text(false);
    assert!(
        screen.contains("Counter Prototype") && screen.contains("Prototype Count: 0"),
        "sandboxed preview rendered inside ub:\n{screen}"
    );

    // Verify step 1 received explicit preview error JSON.
    {
        let reqs = backend.requests.lock().unwrap();
        let tool_msgs: Vec<&str> = reqs[2]
            .messages
            .iter()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .filter_map(|m| m.get("content").and_then(Value::as_str))
            .collect();
        assert!(
            tool_msgs
                .iter()
                .any(|s| s.contains("\"status\": \"error\"")),
            "broken preview error reported to model: {tool_msgs:?}"
        );
    }

    // Interact with the sandboxed preview (Tab to button, Enter to press [+1])!
    let tab_btn = host
        .find_by_test_id("preview-key-tab")
        .expect("preview tab");
    host.press_node(tab_btn).unwrap();
    let enter_btn = host
        .find_by_test_id("preview-key-enter")
        .expect("preview enter");
    host.press_node(enter_btn).unwrap();
    vt.render(&mut host);
    assert!(
        vt.text(false).contains("Prototype Count: 1"),
        "preview counter incremented interactively:\n{}",
        vt.text(false)
    );

    // Unconditional host-owned [close] button dismisses preview safely.
    let close_btn = host
        .find_by_test_id("btn-close-preview")
        .expect("close preview btn");
    host.press_node(close_btn).unwrap();
    vt.render(&mut host);
    assert!(!data.preview_active(), "preview closed by host");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ibex_containment_fault_recovers_without_corrupting_state() {
    let dir = temp_dir("ibex-fault");
    unbridled::config::write_key_line(&dir, "OPENROUTER_API_KEY", "sk-or-v1-testkey999").unwrap();
    let backend = ScriptedBackend::new("ibex_fault_recovery");
    let opts = Options::offline(Some(dir.clone()), dir.clone(), backend.clone());

    let plan = contract::compile_path_terminal(&terminal_contract_path())
        .expect("compile terminal.contract");
    let data = UnbridledData::new(opts);
    let mut host = terminal_links::boot(plan, "/", data.clone(), (), Mode::Inline, 100, 24)
        .expect("boot unbridled");
    let mut vt = Vt::new(&host);
    vt.render(&mut host);

    submit_prompt(&mut host, "Test ibex timeout containment.");
    pump_until(&mut host, &mut vt, Duration::from_secs(10), |vt| {
        !data.is_busy()
            && vt
                .text(true)
                .contains("Recovered cleanly after containment fault.")
    });

    // Timed-out call's staged `dirty` mutation MUST NOT have committed; recovery call succeeded!
    assert_eq!(data.state_rev(), 1);
    assert_eq!(data.state_value("dirty"), None);
    assert_eq!(data.state_value("clean"), Some(json!(99)));

    let _ = std::fs::remove_dir_all(&dir);
}
