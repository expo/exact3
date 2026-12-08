//! Sandboxed live `.contract` (+ optional `ibex3` reducer) preview surface for `ub`.
//!
//! Never reloads or replaces `ub`'s outer shell plan. Each preview compiles and boots
//! in its own isolated `exact_terminal::Host` instance, validates completely before
//! swapping in (retaining any prior working preview on compile/boot failure), and
//! keeps escape/close controls strictly host-owned.

use crate::sdui::{PreviewRequest, UB_SCHEMA_VERSION};
use exact_js_api::{CallSignature, CompiledModule, EngineConfig};
use exact_js_ibex_compile::compile_module;
use exact_js_value::Shape;
use exact_plan::{Items, Plan, Value as PlanValue};
use exact_terminal::ibex::IbexModule;
use exact_terminal::{CallHandler, Host, Key, Mode};
use serde_json::{json, Value};

const MIN_COLS: usize = 36;
const MAX_COLS: usize = 100;
const DEFAULT_COLS: usize = 76;
const MIN_ROWS: usize = 5;
const MAX_ROWS: usize = 20;
const DEFAULT_ROWS: usize = 12;

/// Optional `ibex3` reducer backing `session(...)` calls inside a previewed `.contract`.
struct PreviewReducer {
    module: IbexModule,
    state: Value,
    last_error: String,
}

impl PreviewReducer {
    fn compile_module_from_source(source: &str) -> Result<CompiledModule, String> {
        let wrapped = format!(
            "{source}\n\
export function __ub_preview_call(inputJson: string): string {{\n\
  const inp = JSON.parse(inputJson);\n\
  const fnRef = typeof call === \"function\" ? call : (typeof step === \"function\" ? step : null);\n\
  if (!fnRef) {{ throw new Error(\"preview reducer must define `function call(state, source, args)` or `function step(state, source, args)`\"); }}\n\
  const out = fnRef(inp.state, inp.source, inp.args);\n\
  if (out && typeof out === \"object\" && Object.prototype.hasOwnProperty.call(out, \"value\")) {{\n\
    return JSON.stringify({{ state: out.state !== undefined ? out.state : inp.state, value: out.value }});\n\
  }}\n\
  return JSON.stringify({{ state: inp.state, value: out === undefined ? null : out }});\n\
}}\n"
        );
        compile_module("preview_reducer.ts", &wrapped)
            .map_err(|fault| format!("preview reducer compile error: {fault}"))
    }

    fn from_compiled(compiled: CompiledModule, initial_state: Value) -> Result<Self, String> {
        let config = EngineConfig {
            runaway_timeout_ms: 1_000,
            ..EngineConfig::default()
        };
        let module = IbexModule::new(compiled, config)?;
        Ok(Self {
            module,
            state: initial_state,
            last_error: String::new(),
        })
    }
}

/// Validated, compiled `.contract` (+ optional `ibex3` reducer) preview artifact.
///
/// Strictly `Send + Clone` so compilation and boot-validation run off the UI loop on
/// the background agent thread, and mounting on the UI thread never blocks or fails.
#[derive(Clone, Debug)]
pub struct CompiledPreview {
    pub title: String,
    pub cols: usize,
    pub rows: usize,
    pub plan_bytes: Vec<u8>,
    pub reducer_module: Option<CompiledModule>,
    pub initial_state: Value,
    pub initial_lines: Vec<String>,
}

impl CompiledPreview {
    /// Compile and validate a [`PreviewRequest`] off the UI thread.
    ///
    /// Performs a full dry-run boot and frame render so broken `.contract` or reducer
    /// errors are caught cleanly before replacing any active preview.
    pub fn compile_and_validate(req: &PreviewRequest) -> Result<Self, String> {
        if req.ub != UB_SCHEMA_VERSION {
            return Err(format!(
                "unsupported preview schema version `ub: {}` (expected {})",
                req.ub, UB_SCHEMA_VERSION
            ));
        }
        if req.contract.trim().is_empty() {
            return Err("ui.preview requires non-empty `contract` source".into());
        }
        let cols = req.width.unwrap_or(DEFAULT_COLS).clamp(MIN_COLS, MAX_COLS);
        let rows = req.height.unwrap_or(DEFAULT_ROWS).clamp(MIN_ROWS, MAX_ROWS);
        let title = if req.title.trim().is_empty() {
            "Contract Preview".to_string()
        } else {
            req.title.trim().to_string()
        };

        let plan = contract::compile_terminal(&req.contract)
            .map_err(|errs| format!("preview `.contract` compile error: {errs:?}"))?;
        let plan_bytes = plan.encode();
        let reducer_module = match req.reducer.as_deref().map(str::trim) {
            Some(src) if !src.is_empty() => Some(PreviewReducer::compile_module_from_source(src)?),
            _ => None,
        };

        let dry_run = PreviewRuntime::boot_parts(
            title.clone(),
            cols,
            rows,
            plan,
            reducer_module.clone(),
            req.initial_state.clone(),
        )?;
        let initial_lines = dry_run.lines().to_vec();

        Ok(Self {
            title,
            cols,
            rows,
            plan_bytes,
            reducer_module,
            initial_state: req.initial_state.clone(),
            initial_lines,
        })
    }
}

struct PreviewCallHandler {
    reducer: Option<PreviewReducer>,
}

impl CallHandler for PreviewCallHandler {
    fn call(&mut self, source: &str, args: &[PlanValue]) -> Result<PlanValue, String> {
        let Some(reducer) = self.reducer.as_mut() else {
            return Err(format!(
                "preview `.contract` called `{source}` but no `reducer` was provided"
            ));
        };
        let json_args: Vec<Value> = args.iter().map(plan_value_to_json).collect();
        let payload = serde_json::to_string(&json!({
            "state": reducer.state,
            "source": source,
            "args": json_args,
        }))
        .map_err(|e| format!("serialize preview call: {e}"))?;
        let sig = CallSignature {
            args: vec![Shape::String],
            result: Some(Shape::String),
        };
        let reply = reducer
            .module
            .call("__ub_preview_call", &[PlanValue::str(&payload)], Some(&sig))
            .map_err(|fault| {
                let msg = format!("{fault}");
                reducer.last_error = msg.clone();
                msg
            })?;
        let raw = reply
            .as_str()
            .ok_or_else(|| "preview reducer returned non-string envelope".to_string())?;
        let parsed: Value =
            serde_json::from_str(raw).map_err(|e| format!("parse preview reducer reply: {e}"))?;
        if let Some(next_state) = parsed.get("state") {
            reducer.state = next_state.clone();
        }
        reducer.last_error.clear();
        let val = parsed.get("value").cloned().unwrap_or(Value::Null);
        Ok(json_to_plan_value(&val))
    }
}

/// Isolated live `.contract` preview host rendered as cell lines inside `ub`.
pub struct PreviewRuntime {
    pub title: String,
    pub cols: usize,
    pub rows: usize,
    pub interaction_count: u64,
    pub last_status: String,
    host: Host<PreviewCallHandler>,
    lines: Vec<String>,
}

impl PreviewRuntime {
    /// Validate, compile, boot, and paint a [`PreviewRequest`] off the shell plan.
    pub fn build(req: &PreviewRequest) -> Result<Self, String> {
        let compiled = CompiledPreview::compile_and_validate(req)?;
        Self::from_compiled(&compiled)
    }

    /// Mount an already-validated [`CompiledPreview`] on the UI thread.
    pub fn from_compiled(compiled: &CompiledPreview) -> Result<Self, String> {
        let plan = Plan::decode_terminal(&compiled.plan_bytes)
            .map_err(|err| format!("decode preview plan: {err:?}"))?;
        Self::boot_parts(
            compiled.title.clone(),
            compiled.cols,
            compiled.rows,
            plan,
            compiled.reducer_module.clone(),
            compiled.initial_state.clone(),
        )
    }

    fn boot_parts(
        title: String,
        cols: usize,
        rows: usize,
        plan: Plan,
        reducer_module: Option<CompiledModule>,
        initial_state: Value,
    ) -> Result<Self, String> {
        let reducer = match reducer_module {
            Some(m) => Some(PreviewReducer::from_compiled(m, initial_state)?),
            None => None,
        };
        let handler = PreviewCallHandler { reducer };
        let mut host = Host::boot(plan, "/", handler, (), Mode::Fullscreen, cols, rows)
            .map_err(|e| format!("preview host boot failed: {e}"))?;
        let lines = render_host_lines(&mut host, rows);
        Ok(Self {
            title,
            cols,
            rows,
            interaction_count: 0,
            last_status: format!("{cols}×{rows} ready"),
            host,
            lines,
        })
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Forward a named key (`Tab`, `Enter`, `Space`, `ArrowUp`, `ArrowDown`, `ArrowLeft`,
    /// `ArrowRight`, `Backspace`, `Escape`, or single char) into the sandboxed preview.
    pub fn send_key(&mut self, key_spec: &str) {
        let key = match key_spec {
            "Tab" => Key::Named("Tab"),
            "BackTab" | "Shift+Tab" => Key::Named("BackTab"),
            "Enter" => Key::Named("Enter"),
            "Space" | " " => Key::Char(' '),
            "ArrowUp" | "Up" => Key::Named("ArrowUp"),
            "ArrowDown" | "Down" => Key::Named("ArrowDown"),
            "ArrowLeft" | "Left" => Key::Named("ArrowLeft"),
            "ArrowRight" | "Right" => Key::Named("ArrowRight"),
            "Backspace" => Key::Named("Backspace"),
            "Escape" => Key::Named("Escape"),
            other => {
                let mut chars = other.chars();
                if let (Some(ch), None) = (chars.next(), chars.next()) {
                    Key::Char(ch)
                } else {
                    self.send_text(other);
                    return;
                }
            }
        };
        match self.host.handle_key(key) {
            Ok(_) => {
                self.interaction_count += 1;
                self.last_status = format!("sent {key_spec}");
            }
            Err(err) => {
                self.last_status = format!("key error: {err}");
            }
        }
        self.lines = render_host_lines(&mut self.host, self.rows);
    }

    /// Type a sequence of characters into the sandboxed preview.
    pub fn send_text(&mut self, text: &str) {
        for ch in text.chars() {
            let key = if ch == '\n' {
                Key::Named("Enter")
            } else {
                Key::Char(ch)
            };
            let _ = self.host.handle_key(key);
        }
        self.interaction_count += 1;
        self.last_status = format!("typed {} chars", text.chars().count());
        self.lines = render_host_lines(&mut self.host, self.rows);
    }

    /// Convert current preview snapshot into a `PlanValue` matching `PreviewView` in `terminal.contract`.
    pub fn to_plan_value(&self) -> PlanValue {
        let rows: Vec<PlanValue> = self
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                PlanValue::Record(Items::from(vec![
                    PlanValue::str(&format!("p{i}")),
                    PlanValue::str(line),
                ]))
            })
            .collect();
        PlanValue::Record(Items::from(vec![
            PlanValue::Bool(true),
            PlanValue::str(&self.title),
            PlanValue::str(&self.last_status),
            PlanValue::List(Items::from(rows)),
        ]))
    }

    pub fn empty_plan_value() -> PlanValue {
        PlanValue::Record(Items::from(vec![
            PlanValue::Bool(false),
            PlanValue::str(""),
            PlanValue::str(""),
            PlanValue::List(Items::from(Vec::new())),
        ]))
    }
}

fn render_host_lines(host: &mut Host<PreviewCallHandler>, rows: usize) -> Vec<String> {
    let staged = host.stage_frame();
    let grid = staged.grid.clone();
    host.commit_presented(staged);

    let mut out: Vec<String> = grid
        .text()
        .lines()
        .take(rows)
        .map(|l| l.trim_end().to_string())
        .collect();
    while out.len() > 1 && out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

fn plan_value_to_json(v: &PlanValue) -> Value {
    match v {
        PlanValue::Unit => Value::Null,
        PlanValue::Bool(b) => Value::Bool(*b),
        PlanValue::Number(n) => serde_json::Number::from_f64(*n)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        PlanValue::HeapStr(_) | PlanValue::InlineStr(_) => {
            Value::String(v.as_str().unwrap_or("").to_string())
        }
        PlanValue::Option(opt) => match opt {
            Some(inner) => plan_value_to_json(inner),
            None => Value::Null,
        },
        PlanValue::List(items) | PlanValue::Record(items) => {
            Value::Array(items.iter().map(plan_value_to_json).collect())
        }
    }
}

fn json_to_plan_value(v: &Value) -> PlanValue {
    match v {
        Value::Null => PlanValue::Unit,
        Value::Bool(b) => PlanValue::Bool(*b),
        Value::Number(n) => PlanValue::Number(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => PlanValue::str(s),
        Value::Array(arr) => PlanValue::List(Items::from(
            arr.iter().map(json_to_plan_value).collect::<Vec<_>>(),
        )),
        Value::Object(map) => {
            if let Some(Value::Array(fields)) = map.get("$record") {
                return PlanValue::Record(Items::from(
                    fields.iter().map(json_to_plan_value).collect::<Vec<_>>(),
                ));
            }
            PlanValue::Record(Items::from(
                map.values().map(json_to_plan_value).collect::<Vec<_>>(),
            ))
        }
    }
}
