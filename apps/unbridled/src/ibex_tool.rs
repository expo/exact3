//! In-process `ibex3` TypeScript/JavaScript execution tool, host-owned versioned
//! `state.json` store, session `lib/*.ts` module loader, and `@ub/ui` prelude.
//!
//! Architecture:
//! - Disposable `ibex3` realms per invocation (`IbexEngine`, hard memory/timeout/fuel
//!   containment, intrinsic lockdown, automatic replacement after containment faults).
//! - Explicit durable host-owned session state (`$SESSION_DIR/state.json`) with monotonic
//!   revisions and atomic commits only after a call succeeds and passes quota checks.
//! - Reusable session TypeScript modules (`$SESSION_DIR/lib/<name>.ts`) plus the built-in
//!   `@ub/ui` pure data-builder prelude (`ub: 1` wire schema) for SDUI panels, entries,
//!   interactive forms (`ui.ask`), and sandboxed `.contract` previews (`ui.preview`).

use crate::sdui::{AskRequest, PreviewRequest, SduiDoc, UB_SCHEMA_VERSION};
use exact_js_api::{CallSignature, CompiledModule, EngineConfig, JsEngine, RuntimeFault};
use exact_js_ibex::IbexEngine;
use exact_js_ibex_compile::compile_module;
use exact_js_value::Shape;
use exact_plan::Value as PlanValue;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Maximum serialized size of `state.json` (1 MiB).
pub const MAX_STATE_BYTES: usize = 1_048_576;
/// Maximum number of top-level keys in `state.json`.
pub const MAX_STATE_KEYS: usize = 512;
/// Maximum size of a single saved session module in `lib/<name>.ts` (256 KiB).
pub const MAX_MODULE_BYTES: usize = 262_144;
/// Default `ibex3` turn timeout in milliseconds.
pub const DEFAULT_IBEX_TIMEOUT_MS: u64 = 5_000;
/// Maximum `ibex3` turn timeout in milliseconds.
pub const MAX_IBEX_TIMEOUT_MS: u64 = 30_000;

/// Host-owned durable session KV state (`state.json`) and reusable module directory (`lib/`).
#[derive(Clone, Debug)]
pub struct StateStore {
    pub session_dir: Option<PathBuf>,
    pub rev: u64,
    pub data: Map<String, Value>,
    last_written_hash: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct DiskState {
    rev: u64,
    data: Map<String, Value>,
}

impl StateStore {
    pub fn new(session_dir: Option<PathBuf>) -> Self {
        let mut store = Self {
            session_dir,
            rev: 0,
            data: Map::new(),
            last_written_hash: 0,
        };
        let _ = store.save();
        store
    }

    pub fn state_path(&self) -> Option<PathBuf> {
        self.session_dir.as_ref().map(|d| d.join("state.json"))
    }

    pub fn lib_dir(&self) -> Option<PathBuf> {
        self.session_dir.as_ref().map(|d| d.join("lib"))
    }

    pub fn state_path_display(&self) -> String {
        self.state_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(in-memory)".into())
    }

    /// Persist `state.json` atomically after validating quotas.
    pub fn save(&mut self) -> Result<(), String> {
        if self.data.len() > MAX_STATE_KEYS {
            return Err(format!(
                "state.json key limit exceeded ({} > {MAX_STATE_KEYS})",
                self.data.len()
            ));
        }
        let disk = DiskState {
            rev: self.rev,
            data: self.data.clone(),
        };
        let serialized = serde_json::to_string_pretty(&disk)
            .map_err(|e| format!("serialize state.json: {e}"))?;
        if serialized.len() > MAX_STATE_BYTES {
            return Err(format!(
                "state.json size limit exceeded ({} > {MAX_STATE_BYTES} bytes)",
                serialized.len()
            ));
        }
        let Some(path) = self.state_path() else {
            self.last_written_hash = fnv1a_64(serialized.as_bytes());
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create session dir {}: {e}", parent.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{serialized}\n"))
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("commit {}: {e}", path.display()))?;
        self.last_written_hash = fnv1a_64(serialized.as_bytes());
        Ok(())
    }

    /// Reload `state.json` if edited externally on disk (e.g. via `bash`).
    pub fn reload_if_modified(&mut self) -> Result<bool, String> {
        let Some(path) = self.state_path() else {
            return Ok(false);
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Ok(false);
        };
        let hash = fnv1a_64(raw.trim_end().as_bytes());
        if hash == self.last_written_hash {
            return Ok(false);
        }
        let parsed: Value =
            serde_json::from_str(&raw).map_err(|e| format!("invalid state.json on disk: {e}"))?;
        let next_data = if let Some(obj) = parsed.get("data").and_then(Value::as_object) {
            obj.clone()
        } else if let Some(obj) = parsed.as_object() {
            obj.clone()
        } else {
            return Err("state.json must be a JSON object or {\"rev\": N, \"data\": {...}}".into());
        };
        if next_data.len() > MAX_STATE_KEYS {
            return Err(format!(
                "state.json on disk exceeds key limit ({} > {MAX_STATE_KEYS})",
                next_data.len()
            ));
        }
        self.data = next_data;
        self.rev = parsed
            .get("rev")
            .and_then(Value::as_u64)
            .unwrap_or(self.rev)
            .max(self.rev + 1);
        self.last_written_hash = hash;
        Ok(true)
    }

    /// Atomically apply staged state mutations against `expected_rev` (rejecting stale commits).
    pub fn commit_ops(&mut self, expected_rev: u64, ops: &[StateOp]) -> Result<u64, String> {
        if ops.is_empty() {
            return Ok(self.rev);
        }
        if expected_rev != self.rev {
            return Err(format!(
                "stale state commit refused (expected rev {expected_rev}, current rev {})",
                self.rev
            ));
        }
        let mut staged = self.data.clone();
        for op in ops {
            match op {
                StateOp::Set { key, value } => {
                    if key.trim().is_empty() {
                        return Err("state.set requires a non-empty key".into());
                    }
                    staged.insert(key.clone(), value.clone());
                }
                StateOp::Delete { key } => {
                    staged.remove(key);
                }
                StateOp::Clear => {
                    staged.clear();
                }
            }
        }
        if staged.len() > MAX_STATE_KEYS {
            return Err(format!(
                "state commit refused: key count {} exceeds limit {MAX_STATE_KEYS}",
                staged.len()
            ));
        }
        let next_rev = self.rev + 1;
        let check = serde_json::to_string(&DiskState {
            rev: next_rev,
            data: staged.clone(),
        })
        .map_err(|e| format!("serialize staged state: {e}"))?;
        if check.len() > MAX_STATE_BYTES {
            return Err(format!(
                "state commit refused: serialized size {} exceeds limit {MAX_STATE_BYTES} bytes",
                check.len()
            ));
        }
        self.data = staged;
        self.rev = next_rev;
        self.save()?;
        Ok(self.rev)
    }

    /// List saved session module stems in `$SESSION_DIR/lib/`.
    pub fn list_modules(&self) -> Vec<String> {
        let Some(dir) = self.lib_dir() else {
            return Vec::new();
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in rd.flatten() {
            let path = entry.path();
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                if matches!(ext, "ts" | "js" | "mjs") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        names.push(stem.to_string());
                    }
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Read a session module from `$SESSION_DIR/lib/<name>.{ts,js,mjs}`.
    pub fn read_module(&self, name: &str) -> Result<String, String> {
        validate_module_name(name)?;
        let Some(dir) = self.lib_dir() else {
            return Err(format!(
                "session module `{name}` unavailable (no session directory)"
            ));
        };
        for ext in ["ts", "js", "mjs"] {
            let p = dir.join(format!("{name}.{ext}"));
            if p.is_file() {
                return std::fs::read_to_string(&p)
                    .map_err(|e| format!("read {}: {e}", p.display()));
            }
        }
        Err(format!(
            "session module `./lib/{name}` not found in {}",
            dir.display()
        ))
    }

    /// Commit staged `lib.save` / `lib.remove` operations atomically.
    pub fn commit_lib_ops(&self, ops: &[LibOp]) -> Result<Vec<String>, String> {
        if ops.is_empty() {
            return Ok(Vec::new());
        }
        let Some(dir) = self.lib_dir() else {
            return Err("lib.save requires a disk-backed session directory".into());
        };
        for op in ops {
            match op {
                LibOp::Save { name, source } => {
                    validate_module_name(name)?;
                    if source.len() > MAX_MODULE_BYTES {
                        return Err(format!(
                            "module `{name}` exceeds {MAX_MODULE_BYTES} byte limit"
                        ));
                    }
                }
                LibOp::Remove { name } => validate_module_name(name)?,
            }
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let mut changed = Vec::new();
        for op in ops {
            match op {
                LibOp::Save { name, source } => {
                    let path = dir.join(format!("{name}.ts"));
                    let tmp = dir.join(format!("{name}.ts.tmp"));
                    std::fs::write(&tmp, source)
                        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
                    std::fs::rename(&tmp, &path)
                        .map_err(|e| format!("commit {}: {e}", path.display()))?;
                    changed.push(format!("saved ./lib/{name}.ts"));
                }
                LibOp::Remove { name } => {
                    for ext in ["ts", "js", "mjs"] {
                        let p = dir.join(format!("{name}.{ext}"));
                        if p.exists() {
                            let _ = std::fs::remove_file(&p);
                        }
                    }
                    changed.push(format!("removed ./lib/{name}"));
                }
            }
        }
        Ok(changed)
    }
}

pub fn validate_module_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(format!(
            "invalid module name `{name}` (expected 1..=64 chars)"
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "invalid module name `{name}` (allowed: ASCII letters, digits, `_`, `-`)"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StateOp {
    Set { key: String, value: Value },
    Delete { key: String },
    Clear,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LibOp {
    Save { name: String, source: String },
    Remove { name: String },
}

#[derive(Clone, Debug, Deserialize)]
struct WireEnvelope {
    ub: u32,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    state_ops: Vec<StateOp>,
    #[serde(default)]
    lib_ops: Vec<LibOp>,
    #[serde(default)]
    sdui_ops: Vec<SduiDoc>,
    #[serde(default)]
    ask: Option<AskRequest>,
    #[serde(default)]
    preview: Option<PreviewRequest>,
}

/// Complete outcome of executing one `ibex` tool snippet.
#[derive(Clone, Debug)]
pub struct IbexOutcome {
    pub value: Value,
    pub console: Vec<String>,
    pub state_ops: Vec<StateOp>,
    pub lib_ops: Vec<LibOp>,
    pub sdui_ops: Vec<SduiDoc>,
    pub ask: Option<AskRequest>,
    pub preview: Option<PreviewRequest>,
    pub elapsed_s: f64,
    pub compile_ms: f64,
    pub exec_ms: f64,
}

/// Context passed into an `ibex3` invocation as immutable snapshot data.
#[derive(Clone, Debug)]
pub struct IbexCallContext<'a> {
    pub cwd: &'a Path,
    pub goal: &'a str,
    pub state_rev: u64,
    pub state_data: &'a Map<String, Value>,
    pub lib_names: &'a [String],
    pub store: &'a StateStore,
}

/// Reusable `ibex3` execution engine with content-hash `.ibc` compilation cache.
pub struct IbexRunner {
    cache: BTreeMap<u64, CompiledModule>,
}

impl Default for IbexRunner {
    fn default() -> Self {
        Self {
            cache: BTreeMap::new(),
        }
    }
}

impl IbexRunner {
    /// Compile and run TypeScript/JavaScript `code` in a fresh contained `ibex3` realm.
    pub fn run(
        &mut self,
        code: &str,
        ctx: &IbexCallContext<'_>,
        timeout_ms: u64,
        cancel: &Arc<AtomicBool>,
    ) -> Result<IbexOutcome, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled before ibex execution".into());
        }
        let start = Instant::now();
        let wrapped = wrap_user_script(code, ctx.store)?;
        let source_hash = fnv1a_64(wrapped.as_bytes());

        let t_compile = Instant::now();
        let compiled = if let Some(cached) = self.cache.get(&source_hash) {
            cached.clone()
        } else {
            let module = compile_module("ub_script.ts", &wrapped)
                .map_err(|fault| format!("ibex compile error: {fault}"))?;
            if self.cache.len() > 64 {
                self.cache.clear();
            }
            self.cache.insert(source_hash, module.clone());
            module
        };
        let compile_ms = t_compile.elapsed().as_secs_f64() * 1000.0;

        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled before ibex execution".into());
        }

        let bounded_timeout = timeout_ms.clamp(100, MAX_IBEX_TIMEOUT_MS);
        let config = EngineConfig {
            runaway_timeout_ms: bounded_timeout,
            ..EngineConfig::default()
        };
        let mut engine = IbexEngine::new(config)
            .map_err(|fault| format!("failed to initialize ibex3 runtime: {fault}"))?;

        let input_json = serde_json::to_string(&json!({
            "ub": UB_SCHEMA_VERSION,
            "cwd": ctx.cwd.display().to_string(),
            "goal": ctx.goal,
            "stateRev": ctx.state_rev,
            "state": ctx.state_data,
            "libs": ctx.lib_names,
        }))
        .map_err(|e| format!("serialize ibex input: {e}"))?;

        let sig = CallSignature {
            args: vec![Shape::String],
            result: Some(Shape::String),
        };

        let t_exec = Instant::now();
        let outcome = engine
            .call_stateless(
                &compiled,
                "__ub_run",
                &[PlanValue::str(&input_json)],
                Some(&sig),
            )
            .map_err(format_runtime_fault)?;
        let exec_ms = t_exec.elapsed().as_secs_f64() * 1000.0;

        let mut reader = exact_plan::bytes::Reader::new(&outcome.value_bytes);
        let decoded = PlanValue::decode(&mut reader)
            .map_err(|e| format!("decode ibex reply bytes: {e:?}"))?;
        let raw_envelope = decoded
            .as_str()
            .ok_or_else(|| "ibex internal error: expected JSON envelope string".to_string())?;
        let env: WireEnvelope = serde_json::from_str(raw_envelope)
            .map_err(|e| format!("parse ibex return envelope: {e}"))?;
        if env.ub != UB_SCHEMA_VERSION {
            return Err(format!(
                "unsupported ibex envelope version `ub: {}` (expected {})",
                env.ub, UB_SCHEMA_VERSION
            ));
        }

        Ok(IbexOutcome {
            value: env.value,
            console: outcome.console_lines,
            state_ops: env.state_ops,
            lib_ops: env.lib_ops,
            sdui_ops: env.sdui_ops,
            ask: env.ask,
            preview: env.preview,
            elapsed_s: start.elapsed().as_secs_f64(),
            compile_ms,
            exec_ms,
        })
    }
}

fn format_runtime_fault(fault: RuntimeFault) -> String {
    format!("{} {fault}", fault.prefix())
}

/// Resolve `import ... from "@ub/ui"` and `import ... from "./lib/<name>"` lines and wrap
/// the model's TypeScript snippet inside `export function __ub_run(inputJson: string): string`.
pub fn wrap_user_script(code: &str, store: &StateStore) -> Result<String, String> {
    let mut lib_blocks = String::new();
    let mut loaded_libs: BTreeSet<String> = BTreeSet::new();
    let mut import_bindings = Vec::new();
    let mut body_lines = Vec::new();

    for line in code.lines() {
        let trimmed = line.trim();
        if let Some((specifier, clause)) = parse_import_line(trimmed) {
            if specifier == "@ub/ui" || specifier == "ub/ui" {
                import_bindings.push(lower_import_binding(clause, "ui")?);
                continue;
            }
            if let Some(stem) = specifier
                .strip_prefix("./lib/")
                .or_else(|| specifier.strip_prefix("lib/"))
            {
                let stem = stem
                    .strip_suffix(".ts")
                    .or_else(|| stem.strip_suffix(".js"))
                    .or_else(|| stem.strip_suffix(".mjs"))
                    .unwrap_or(stem);
                validate_module_name(stem)?;
                let var_name = format!("__ub_mod_{}", stem.replace('-', "_"));
                if loaded_libs.insert(stem.to_string()) {
                    let mod_src = store.read_module(stem)?;
                    lib_blocks.push_str(&inline_session_module(&var_name, &mod_src)?);
                    lib_blocks.push('\n');
                }
                import_bindings.push(lower_import_binding(clause, &var_name)?);
                continue;
            }
            return Err(format!(
                "unsupported import `{specifier}`; import from \"@ub/ui\" or \"./lib/<name>\" (bundle external npm packages into ./lib/<name>.js first)"
            ));
        }
        body_lines.push(line);
    }

    let bindings_src = import_bindings.join("\n");
    let body_src = body_lines.join("\n");

    Ok(format!(
        "{UB_UI_PRELUDE}\n\
export function __ub_run(inputJson: string): string {{\n\
  const __raw = JSON.parse(inputJson);\n\
  const __stateData: Record<string, any> = Object.assign({{}}, __raw.state || {{}});\n\
  const __stateOps: any[] = [];\n\
  const __libOps: any[] = [];\n\
  const __sduiOps: any[] = [];\n\
  let __askReq: any = null;\n\
  let __previewReq: any = null;\n\
  const state = {{\n\
    rev: __raw.stateRev || 0,\n\
    get(key: string, fallback?: any) {{\n\
      return Object.prototype.hasOwnProperty.call(__stateData, key) ? __stateData[key] : fallback;\n\
    }},\n\
    has(key: string): boolean {{\n\
      return Object.prototype.hasOwnProperty.call(__stateData, key);\n\
    }},\n\
    set(key: string, value: any) {{\n\
      const cloned = value === undefined ? null : JSON.parse(JSON.stringify(value));\n\
      __stateData[key] = cloned;\n\
      __stateOps.push({{ op: \"set\", key, value: cloned }});\n\
    }},\n\
    delete(key: string) {{\n\
      delete __stateData[key];\n\
      __stateOps.push({{ op: \"delete\", key }});\n\
    }},\n\
    clear() {{\n\
      for (const k of Object.keys(__stateData)) delete __stateData[k];\n\
      __stateOps.push({{ op: \"clear\" }});\n\
    }},\n\
    keys(): string[] {{ return Object.keys(__stateData); }},\n\
    all(): Record<string, any> {{ return JSON.parse(JSON.stringify(__stateData)); }},\n\
  }};\n\
  const lib = {{\n\
    list(): string[] {{ return (__raw.libs || []).slice(); }},\n\
    save(name: string, source: string) {{\n\
      __libOps.push({{ op: \"save\", name, source }});\n\
    }},\n\
    remove(name: string) {{\n\
      __libOps.push({{ op: \"remove\", name }});\n\
    }},\n\
  }};\n\
  const ui = __ub_make_ui(\n\
    (doc: any) => {{ __sduiOps.push(doc); }},\n\
    (req: any) => {{ __askReq = req; }},\n\
    (req: any) => {{ __previewReq = req; }}\n\
  );\n\
  const ctx = {{ cwd: __raw.cwd || \".\", goal: __raw.goal || \"\", stateRev: __raw.stateRev || 0, state, lib, ui }};\n\
{lib_blocks}\
  function __ub_user(ctx: any, ui: any, state: any, lib: any): any {{\n\
{bindings_src}\n\
{body_src}\n\
  }}\n\
  const __result = __ub_user(ctx, ui, state, lib);\n\
  return JSON.stringify({{\n\
    ub: 1,\n\
    value: __result === undefined ? null : __result,\n\
    state_ops: __stateOps,\n\
    lib_ops: __libOps,\n\
    sdui_ops: __sduiOps,\n\
    ask: __askReq,\n\
    preview: __previewReq,\n\
  }});\n\
}}\n"
    ))
}

fn parse_import_line(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("import ")?.trim();
    let (clause, from_part) = rest.rsplit_once(" from ")?;
    let spec = from_part.trim().trim_end_matches(';').trim();
    let unquoted = spec
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| spec.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))?;
    Some((unquoted, clause.trim()))
}

fn lower_import_binding(clause: &str, target: &str) -> Result<String, String> {
    if let Some(rest) = clause.strip_prefix("* as ") {
        let ident = rest.trim();
        return Ok(format!("const {ident} = {target};"));
    }
    if clause.starts_with('{') && clause.ends_with('}') {
        let inner = &clause[1..clause.len() - 1];
        let mapped: Vec<String> = inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|part| {
                if let Some((orig, alias)) = part.split_once(" as ") {
                    format!("{}: {}", orig.trim(), alias.trim())
                } else {
                    part.to_string()
                }
            })
            .collect();
        return Ok(format!("const {{ {} }} = {target};", mapped.join(", ")));
    }
    if !clause.contains(' ') && !clause.is_empty() {
        return Ok(format!(
            "const {clause} = ({target}.default !== undefined ? {target}.default : {target});"
        ));
    }
    Err(format!("unsupported import clause `{clause}`"))
}

/// Transform a simple TypeScript/JS session module (`export function/const/let/var`)
/// into a scoped namespace variable so it can be inlined cleanly for `ibex3`.
fn inline_session_module(var_name: &str, source: &str) -> Result<String, String> {
    let mut exports: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some((spec, clause)) = parse_import_line(trimmed.trim()) {
            if spec == "@ub/ui" || spec == "ub/ui" {
                lines.push(lower_import_binding(clause, "ui")?);
                continue;
            }
            return Err(format!(
                "nested import `{spec}` inside session module is not yet supported"
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("export default ") {
            lines.push(format!("const __default_export = {rest}"));
            exports.push("default: __default_export".into());
        } else if let Some(rest) = trimmed.strip_prefix("export function ") {
            if let Some(name) = rest.split(['(', '<', ' ']).next().filter(|s| !s.is_empty()) {
                exports.push(name.to_string());
            }
            lines.push(format!("function {rest}"));
        } else if let Some(rest) = trimmed.strip_prefix("export const ") {
            if let Some(name) = rest.split([':', '=', ' ']).next().filter(|s| !s.is_empty()) {
                exports.push(name.to_string());
            }
            lines.push(format!("const {rest}"));
        } else if let Some(rest) = trimmed.strip_prefix("export let ") {
            if let Some(name) = rest.split([':', '=', ' ']).next().filter(|s| !s.is_empty()) {
                exports.push(name.to_string());
            }
            lines.push(format!("let {rest}"));
        } else if let Some(rest) = trimmed
            .strip_prefix("export interface ")
            .or_else(|| trimmed.strip_prefix("export type "))
        {
            let kw = if trimmed.starts_with("export interface ") {
                "interface "
            } else {
                "type "
            };
            lines.push(format!("{kw}{rest}"));
        } else {
            lines.push(line.to_string());
        }
    }
    let body = lines.join("\n");
    let export_obj = exports.join(", ");
    Ok(format!(
        "const {var_name} = (() => {{\n{body}\nreturn {{ {export_obj} }};\n}})();"
    ))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Pure data-emitting `@ub/ui` prelude (wire schema `ub: 1`).
///
/// Widgets return plain serializable JSON descriptors; rendering and interaction
/// belong strictly to the host so future npm packages compose cleanly.
const UB_UI_PRELUDE: &str = r#"
function __ub_make_ui(__emitSdui: any, __emitAsk: any, __emitPreview: any): any {
  const column = (title: string, children: any[] = []) => ({ type: "column", title: title || "", children });
  const row = (children: any[] = []) => ({ type: "row", children });
  const text = (content: string, opts: any = {}) => ({
    type: "text",
    content: String(content),
    tone: opts.tone || "",
    bold: !!opts.bold,
  });
  const metric = (label: string, value: any, opts: any = {}) => ({
    type: "metric",
    label: String(label),
    value: String(value),
    delta: opts.delta ? String(opts.delta) : "",
    tone: opts.tone || "",
  });
  const progress = (label: string, value: number, max: number = 100, opts: any = {}) => ({
    type: "progress",
    label: String(label),
    value: Number(value),
    max: Number(max),
    unit: opts.unit || "",
    tone: opts.tone || "",
  });
  const barChart = (title: string, items: any[], opts: any = {}) => ({
    type: "bar_chart",
    title: String(title || ""),
    max: opts.max !== undefined ? Number(opts.max) : null,
    unit: opts.unit || "",
    items: (items || []).map((it: any) => ({
      label: String(it.label || ""),
      value: Number(it.value || 0),
      tone: it.tone || "",
    })),
  });
  const sparkline = (label: string, values: number[], opts: any = {}) => ({
    type: "sparkline",
    label: String(label),
    values: (values || []).map((v: any) => Number(v)),
    unit: opts.unit || "",
    tone: opts.tone || "",
  });
  const table = (title: string, headers: string[], rows: any[][]) => ({
    type: "table",
    title: String(title || ""),
    headers: (headers || []).map(String),
    rows: (rows || []).map((r: any[]) => r.map(String)),
  });
  const statusList = (title: string, items: any[]) => ({
    type: "status_list",
    title: String(title || ""),
    items: (items || []).map((it: any) => ({
      label: String(it.label || ""),
      status: String(it.status || "pending"),
      detail: it.detail ? String(it.detail) : "",
    })),
  });
  const badge = (label: string, tone: string = "info") => ({ type: "badge", text: String(label), tone });
  const code = (content: string, lang: string = "") => ({ type: "code", lang, content: String(content) });
  const divider = (label: string = "") => ({ type: "divider", label: String(label) });

  const fieldText = (id: string, label: string, opts: any = {}) => ({
    id,
    kind: "text",
    label,
    placeholder: opts.placeholder || "",
    required: !!opts.required,
    default_value: opts.defaultValue !== undefined ? String(opts.defaultValue) : "",
  });
  const fieldSelect = (id: string, label: string, options: string[], opts: any = {}) => ({
    id,
    kind: "select",
    label,
    options: (options || []).map(String),
    required: opts.required !== false,
    default_value: opts.defaultValue !== undefined ? String(opts.defaultValue) : (options[0] || ""),
  });
  const fieldCheckbox = (id: string, label: string, defaultValue: boolean = false) => ({
    id,
    kind: "checkbox",
    label,
    default_value: !!defaultValue,
  });
  const fieldConfirm = (id: string, label: string, defaultValue: boolean = false) => ({
    id,
    kind: "confirm",
    label,
    default_value: !!defaultValue,
  });

  const form = (id: string, title: string, fields: any[], opts: any = {}) => ({
    ub: 1,
    id: String(id),
    title: String(title),
    description: opts.description ? String(opts.description) : "",
    submit_label: opts.submitLabel ? String(opts.submitLabel) : "Submit",
    cancel_label: opts.cancelLabel ? String(opts.cancelLabel) : "Cancel",
    fields: fields || [],
  });
  const confirm = (id: string, title: string, description: string = "") =>
    form(id, title, [fieldConfirm("confirmed", title, true)], {
      description,
      submitLabel: "Confirm",
      cancelLabel: "Cancel",
    });
  const pick = (id: string, title: string, options: string[], opts: any = {}) =>
    form(id, title, [fieldSelect("choice", opts.label || "Choice", options, opts)], {
      description: opts.description || "",
      submitLabel: opts.submitLabel || "Choose",
      cancelLabel: opts.cancelLabel || "Cancel",
    });

  const normalizeDoc = (placement: string, docOrTitle: any, children?: any[]) => {
    if (typeof docOrTitle === "string") {
      return { ub: 1, id: "", title: docOrTitle, placement, clear: false, children: children || [] };
    }
    return Object.assign({ ub: 1, id: "", title: "", placement, clear: false }, docOrTitle || {});
  };

  return {
    version: 1,
    column,
    row,
    text,
    metric,
    progress,
    barChart,
    sparkline,
    table,
    statusList,
    badge,
    code,
    divider,
    fieldText,
    fieldSelect,
    fieldCheckbox,
    fieldConfirm,
    form,
    confirm,
    pick,
    panel(docOrTitle: any, children?: any[]) {
      const doc = normalizeDoc("panel", docOrTitle, children);
      __emitSdui(doc);
      return doc;
    },
    entry(docOrTitle: any, children?: any[]) {
      const doc = normalizeDoc("entry", docOrTitle, children);
      __emitSdui(doc);
      return doc;
    },
    clear() {
      const doc = { ub: 1, placement: "panel", clear: true };
      __emitSdui(doc);
      return doc;
    },
    ask(spec: any) {
      const req = Object.assign({ ub: 1, id: "ask", title: "", description: "", fields: [] }, spec || {});
      __emitAsk(req);
      return req;
    },
    preview(spec: any) {
      const req = Object.assign({ ub: 1, title: "Preview", contract: "", close: false }, spec || {});
      __emitPreview(req);
      return req;
    },
    closePreview() {
      const req = { ub: 1, close: true };
      __emitPreview(req);
      return req;
    },
  };
}
"#;
