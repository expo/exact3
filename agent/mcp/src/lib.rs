//! Session-scoped progressive-discovery stdio MCP (`2025-03-26`) bridge over Exact 3
//! [`AgentManifest`](contract::agent_manifest::AgentManifest) and closed
//! [`exact_operation`] rules (LLP 1213.002, LLP 1216.000, LLP 1216.001).
//!
//! Zero process-wide mutable state (`P12`); zero shipping app binaries link this crate (`P9`).

#![forbid(unsafe_code)]

/// Offline developer workspace preflight MCP session (`LLP 1238.001`).
pub mod dev_preflight;
mod invoke;
mod query;
mod tools;

pub use dev_preflight::DevPreflightSession;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::io::{self, BufRead, Read, Write};

use contract::agent_manifest::{mcp_progressive_tools, AgentManifest};
use exact_operation::form::{Checked, Type};
use exact_operation::{CommitReceipt, DelegationPolicy, EffectCeiling, Reads};
use serde::Serialize;
use serde_json::{json, Value};

/// Maximum incoming JSON-RPC frame size in bytes (LLP 1213.002 D1).
pub const MAX_FRAME_BYTES: usize = 65_536;
/// Maximum retained host-only delegation audit entries per session (LLP 1213.002 D3).
pub const AUDIT_CAP: usize = 128;
/// Maximum retained committed-mutation audit entries per session (LLP 1216.000 D3).
pub const COMMIT_AUDIT_CAP: usize = 128;
/// Maximum candidates accepted per `probe` call.
pub const MAX_PROBE_CANDIDATES: usize = 32;
/// Maximum rows requested/accepted from [`OperationHost::query`] per page (LLP 1216.001 D2).
pub const MAX_QUERY_ROWS: usize = 64;
/// Maximum UTF-8 byte length of an opaque query pagination cursor (LLP 1216.001 D2).
pub const MAX_CURSOR_BYTES: usize = 1_024;
/// Maximum serialized byte size of `exact://context` (LLP 1216.001 D3).
pub const MAX_CONTEXT_BYTES: usize = 4_096;
/// Maximum query parameters carried by [`ContextSnapshot`] (LLP 1216.001 D3).
pub const MAX_CONTEXT_QUERY_PARAMS: usize = 32;
/// Maximum selected entity IDs carried by [`ContextSnapshot`] (LLP 1216.001 D3).
pub const MAX_CONTEXT_SELECTION: usize = 64;
/// Maximum byte length of any single key, value, or selection entry in [`ContextSnapshot`].
pub const MAX_CONTEXT_ENTRY_BYTES: usize = 256;
/// MCP protocol version advertised by `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Owned, session-scoped delegation policy (zero globals, `P12`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedDelegationPolicy {
    pub ceiling: EffectCeiling,
    pub allowed_collections: Option<Vec<u16>>,
    pub max_changed_rows: usize,
    pub max_changed_fields: usize,
}

impl OwnedDelegationPolicy {
    pub fn as_policy(&self) -> DelegationPolicy<'_> {
        DelegationPolicy {
            ceiling: self.ceiling,
            allowed_collections: self.allowed_collections.as_deref(),
            max_changed_rows: self.max_changed_rows,
            max_changed_fields: self.max_changed_fields,
        }
    }
}

/// Cumulative per-session call and mutation limits (LLP 1216.000 D3, `P12`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SessionBudget {
    pub max_calls: u64,
    pub max_commits: u64,
    pub max_total_changed_rows: u64,
    pub max_total_changed_fields: u64,
}

impl Default for SessionBudget {
    fn default() -> Self {
        Self {
            max_calls: 1_024,
            max_commits: 64,
            max_total_changed_rows: 256,
            max_total_changed_fields: 1_024,
        }
    }
}

/// Current cumulative usage tracked against [`SessionBudget`] (LLP 1216.000 D3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SessionBudgetUsage {
    pub calls: u64,
    pub commits: u64,
    pub changed_rows: u64,
    pub changed_fields: u64,
}

/// Owned scalar value used in committed changes, verified approval diffs, and query rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum OwnedValue {
    Text(String),
    Int(i64),
    Bool(bool),
}

/// One engine-verified `before -> after` field change carried inside [`ApprovalRequest`]
/// (LLP 1216.000 D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFieldDiff {
    pub field: u32,
    pub field_name: Option<String>,
    pub before: Option<OwnedValue>,
    pub after: OwnedValue,
    pub redacted: bool,
}

/// Engine-verified net row diff carried inside [`ApprovalRequest`] (LLP 1216.000 D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedDiff {
    pub collection: u16,
    pub collection_name: Option<String>,
    pub key: Vec<OwnedValue>,
    pub fields: Vec<VerifiedFieldDiff>,
}

/// Tamper-proof request handed to [`OperationHost::approve`] before committing a mutating
/// operation (LLP 1216.000 D2).
///
/// Host denial errors (`Err(reason)`) are returned to the MCP client and MUST NOT echo plaintext
/// from fields marked `redacted: true`.
#[derive(Clone, Copy, Debug)]
pub struct ApprovalRequest<'a> {
    pub delegate_id: &'a str,
    pub operation: &'a str,
    pub receipt: CommitReceipt,
    pub changed_rows: usize,
    pub changed_fields: usize,
    pub arguments: &'a [(String, OwnedValue)],
    pub diffs: &'a [VerifiedDiff],
    pub handoff_url: Option<&'a str>,
}

/// Owned net row change passed to [`OperationHost::commit`] after policy and receipt verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedChange {
    pub collection: u16,
    pub key: Vec<OwnedValue>,
    pub fields: Vec<(u32, OwnedValue)>,
}

/// Read-only typed query request handed to [`OperationHost::query`] (LLP 1216.001 D2).
#[derive(Clone, Copy, Debug)]
pub struct QueryRequest<'a> {
    pub query: &'a str,
    pub arguments: &'a [(String, OwnedValue)],
    pub cursor: Option<&'a str>,
    pub max_rows: usize,
}

/// One typed row returned by [`OperationHost::query`] (LLP 1216.001 D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryRow {
    pub collection: u16,
    pub key: Vec<OwnedValue>,
    pub fields: Vec<(u32, OwnedValue)>,
    /// Optional per-row opaque resume cursor used when `max_bytes` truncates a page mid-way.
    pub cursor: Option<String>,
}

/// One bounded page returned by [`OperationHost::query`] (LLP 1216.001 D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPage {
    pub rows: Vec<QueryRow>,
    pub next_cursor: Option<String>,
}

/// Validated active-screen `P10` context served via `exact://context` (LLP 1216.001 D3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextSnapshot {
    pub active_route: String,
    pub query_params: BTreeMap<String, String>,
    pub selection: Vec<String>,
}

/// Host storage, query, and confirmation hooks backing an [`McpSession`]
/// (LLP 1213.002 D1, LLP 1216.000 D2, LLP 1216.001 D2; zero default bodies per `P13`).
pub trait OperationHost {
    type Row: Copy;
    type ReadError: fmt::Display;
    type Snapshot<'a>: Reads<'a, Row = Self::Row, Error = Self::ReadError>
    where
        Self: 'a;

    fn snapshot(&self) -> Self::Snapshot<'_>;

    /// Out-of-band human confirmation hook invoked before committing a mutating write (no default
    /// body, `P13`).
    fn approve(&self, request: &ApprovalRequest<'_>) -> Result<(), String>;

    /// Atomically apply the verified net changes produced by `operation`.
    fn commit(&mut self, operation: &str, changes: &[CommittedChange]) -> Result<(), String>;

    /// Execute a declared read-only query within `request.max_rows` (no default body, `P13`).
    fn query(&self, request: &QueryRequest<'_>) -> Result<QueryPage, String>;
}

/// One registered closed operation exposed through `describe`, `probe`, `dry_run`, and `invoke`.
#[derive(Debug)]
pub struct RegisteredOperation {
    pub name: String,
    pub description: String,
    pub form: Checked,
    pub param_names: Vec<String>,
    pub refusal_codes: Vec<String>,
    pub handoff_route: Option<String>,
}

/// One registered read-only query exposed through `describe` and `query` (LLP 1216.001 D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredQuery {
    pub name: String,
    pub description: String,
    pub read_collections: Vec<u16>,
    pub params: Vec<(String, Type)>,
}

/// Refusal returned when registering an invalid operation or query (`P13`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterError {
    EmptyName,
    DuplicateName(String),
    ParamCountMismatch { expected: usize, found: usize },
    InvalidParamName(String),
    DuplicateParamName(String),
    InvalidHandoffRoute(String),
    EmptyReadCollections,
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyName => write!(f, "name must not be empty"),
            Self::DuplicateName(n) => write!(f, "duplicate name `{n}`"),
            Self::ParamCountMismatch { expected, found } => {
                write!(f, "expected {expected} parameter names, found {found}")
            }
            Self::InvalidParamName(p) => write!(f, "invalid parameter name `{p}`"),
            Self::DuplicateParamName(p) => write!(f, "duplicate parameter name `{p}`"),
            Self::InvalidHandoffRoute(msg) => write!(f, "invalid handoff route: {msg}"),
            Self::EmptyReadCollections => {
                write!(f, "query must declare at least one read collection")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

/// Refusal returned by [`McpSession::set_context`] when a [`ContextSnapshot`] violates `P10` or
/// size bounds (LLP 1216.001 D3, `P13`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextError {
    InvalidRoute(String),
    TooManyQueryParams { found: usize, limit: usize },
    TooManySelectionItems { found: usize, limit: usize },
    InvalidEntry(String),
    TooLarge { bytes: usize, limit: usize },
}

impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoute(msg) => write!(f, "invalid active route: {msg}"),
            Self::TooManyQueryParams { found, limit } => {
                write!(f, "context has {found} query_params (limit {limit})")
            }
            Self::TooManySelectionItems { found, limit } => {
                write!(f, "context has {found} selection entries (limit {limit})")
            }
            Self::InvalidEntry(msg) => write!(f, "invalid context entry: {msg}"),
            Self::TooLarge { bytes, limit } => {
                write!(f, "serialized context is {bytes} bytes (limit {limit})")
            }
        }
    }
}

impl std::error::Error for ContextError {}

/// One host-only delegation audit entry recorded on `McpSession` (LLP 1213.002 D3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AuditEntry {
    pub seq: u64,
    pub delegate_id: String,
    pub operation: String,
    pub kind: String,
    pub outcome: String,
    pub committed: bool,
    pub receipt: Option<String>,
    pub read_count: usize,
    pub changed_rows: usize,
    pub changed_fields: usize,
    pub handoff_url: Option<String>,
}

/// Session-scoped stdio MCP server over one [`AgentManifest`] and [`OperationHost`] (`P12`).
pub struct McpSession<H> {
    pub(crate) manifest: AgentManifest,
    pub(crate) policy: OwnedDelegationPolicy,
    pub(crate) budget: SessionBudget,
    pub(crate) usage: SessionBudgetUsage,
    pub(crate) delegate_id: String,
    pub(crate) host: H,
    pub(crate) operations: BTreeMap<String, RegisteredOperation>,
    pub(crate) queries: BTreeMap<String, RegisteredQuery>,
    pub(crate) collection_names: BTreeMap<u16, String>,
    pub(crate) field_names: BTreeMap<(u16, u32), String>,
    pub(crate) redacted_fields: BTreeSet<(u16, u32)>,
    pub(crate) context: Option<ContextSnapshot>,
    initialized: bool,
    pub(crate) commit_epoch: u64,
    audit_seq: u64,
    audit_log: VecDeque<AuditEntry>,
    commit_audit_log: VecDeque<AuditEntry>,
}

impl<H: OperationHost> McpSession<H> {
    pub fn new(
        manifest: AgentManifest,
        policy: OwnedDelegationPolicy,
        delegate_id: impl Into<String>,
        host: H,
    ) -> Self {
        Self {
            manifest,
            policy,
            budget: SessionBudget::default(),
            usage: SessionBudgetUsage::default(),
            delegate_id: delegate_id.into(),
            host,
            operations: BTreeMap::new(),
            queries: BTreeMap::new(),
            collection_names: BTreeMap::new(),
            field_names: BTreeMap::new(),
            redacted_fields: BTreeSet::new(),
            context: None,
            initialized: false,
            commit_epoch: 0,
            audit_seq: 0,
            audit_log: VecDeque::new(),
            commit_audit_log: VecDeque::new(),
        }
    }

    /// Configure cumulative per-session call and mutation budgets (LLP 1216.000 D3).
    pub fn set_session_budget(&mut self, budget: SessionBudget) {
        self.budget = budget;
    }

    /// Return the configured [`SessionBudget`].
    pub fn session_budget(&self) -> SessionBudget {
        self.budget
    }

    /// Return current cumulative usage against [`SessionBudget`].
    pub fn budget_usage(&self) -> SessionBudgetUsage {
        self.usage
    }

    pub fn set_collection_name(&mut self, collection: u16, name: impl Into<String>) {
        self.collection_names.insert(collection, name.into());
    }

    pub fn set_field_name(&mut self, collection: u16, field: u32, name: impl Into<String>) {
        self.field_names.insert((collection, field), name.into());
    }

    /// Mark `(collection, field)` as sensitive so agent-facing `dry_run` and `query` outputs scrub
    /// its plaintext to `"[redacted]"` while preserving exact receipt hashes (LLP 1216.001 D4).
    pub fn redact_field(&mut self, collection: u16, field: u32) {
        self.redacted_fields.insert((collection, field));
    }

    pub fn register_operation(&mut self, op: RegisteredOperation) -> Result<(), RegisterError> {
        if op.name.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        if self.operations.contains_key(&op.name) {
            return Err(RegisterError::DuplicateName(op.name));
        }
        let expected = op.form.form().params().count();
        if op.param_names.len() != expected {
            return Err(RegisterError::ParamCountMismatch {
                expected,
                found: op.param_names.len(),
            });
        }
        let mut seen = BTreeSet::new();
        for p in &op.param_names {
            if p.trim().is_empty() {
                return Err(RegisterError::InvalidParamName(p.clone()));
            }
            if !seen.insert(p.as_str()) {
                return Err(RegisterError::DuplicateParamName(p.clone()));
            }
        }
        if let Some(route) = &op.handoff_route {
            validate_handoff_route(route, &seen, &self.manifest)?;
        }
        self.operations.insert(op.name.clone(), op);
        Ok(())
    }

    /// Register a declared read-only query exposed through `describe` and `query` (LLP 1216.001 D2).
    pub fn register_query(&mut self, mut query: RegisteredQuery) -> Result<(), RegisterError> {
        if query.name.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        if self.queries.contains_key(&query.name) {
            return Err(RegisterError::DuplicateName(query.name));
        }
        if query.read_collections.is_empty() {
            return Err(RegisterError::EmptyReadCollections);
        }
        query.read_collections.sort_unstable();
        query.read_collections.dedup();
        let mut seen = BTreeSet::new();
        for (param, _) in &query.params {
            if param.trim().is_empty() {
                return Err(RegisterError::InvalidParamName(param.clone()));
            }
            if !seen.insert(param.as_str()) {
                return Err(RegisterError::DuplicateParamName(param.clone()));
            }
        }
        self.queries.insert(query.name.clone(), query);
        Ok(())
    }

    /// Update the active-screen `P10` context served via `exact://context` (LLP 1216.001 D3).
    pub fn set_context(&mut self, context: Option<ContextSnapshot>) -> Result<(), ContextError> {
        if let Some(ctx) = &context {
            validate_context_snapshot(ctx, &self.manifest, self.commit_epoch)?;
        }
        self.context = context;
        Ok(())
    }

    /// Borrow the host-only bounded delegation audit ring (never exposed over MCP `describe`).
    pub fn audit_log(&self) -> &VecDeque<AuditEntry> {
        &self.audit_log
    }

    /// Borrow the dedicated host-only committed-mutation audit ring, immune to eviction by read
    /// calls (`probe`, `dry_run`, `describe`, `query`, `resources/read`) (LLP 1216.000 D3).
    pub fn commit_audit_log(&self) -> &VecDeque<AuditEntry> {
        &self.commit_audit_log
    }

    /// Borrow the underlying host.
    pub fn host(&self) -> &H {
        &self.host
    }

    /// Mutably borrow the underlying host (for tests or host-side updates).
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Monotonic count of committed mutations in this session.
    pub fn commit_epoch(&self) -> u64 {
        self.commit_epoch
    }

    /// Serve newline-delimited JSON-RPC 2.0 / MCP requests with bounded per-line memory
    /// (`MAX_FRAME_BYTES`, LLP 1213.002 D1).
    pub fn serve_stdio<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> io::Result<()> {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let read = reader
                .by_ref()
                .take((MAX_FRAME_BYTES + 2) as u64)
                .read_until(b'\n', &mut buf)?;
            if read == 0 {
                break;
            }
            let ended_with_newline = buf.last() == Some(&b'\n');
            let content_len = if ended_with_newline {
                let mut len = buf.len() - 1;
                if len > 0 && buf[len - 1] == b'\r' {
                    len -= 1;
                }
                len
            } else {
                buf.len()
            };

            if content_len > MAX_FRAME_BYTES {
                if !ended_with_newline {
                    drain_to_newline(&mut reader)?;
                }
                let err = jsonrpc_error(
                    Value::Null,
                    -32600,
                    &format!("frame exceeds {MAX_FRAME_BYTES} byte limit"),
                );
                writeln!(writer, "{err}")?;
                writer.flush()?;
                continue;
            }

            let line = match core::str::from_utf8(&buf[..content_len]) {
                Ok(s) => s,
                Err(_) => {
                    let err = jsonrpc_error(Value::Null, -32700, "invalid UTF-8 in JSON-RPC frame");
                    writeln!(writer, "{err}")?;
                    writer.flush()?;
                    continue;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = self.handle_line(line) {
                writeln!(writer, "{reply}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }

    /// Handle a single JSON-RPC 2.0 / MCP request line. Returns `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        if line.len() > MAX_FRAME_BYTES {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                &format!("frame exceeds {MAX_FRAME_BYTES} byte limit"),
            ));
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(jsonrpc_error(
                    Value::Null,
                    -32700,
                    &format!("parse error: {err}"),
                ));
            }
        };
        let Some(obj) = value.as_object() else {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "JSON-RPC request must be an object",
            ));
        };
        let has_id = obj.contains_key("id");
        let id = obj.get("id").cloned().unwrap_or(Value::Null);
        if has_id && !(id.is_number() || id.is_string() || id.is_null()) {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "JSON-RPC id must be a string, number, or null",
            ));
        }
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return has_id
                .then(|| jsonrpc_error(id, -32600, "missing or invalid jsonrpc version \"2.0\""));
        }
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return has_id.then(|| jsonrpc_error(id, -32600, "missing string method"));
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        // Notifications (absent `id`) never emit a reply.
        // `notifications/initialized` acknowledges a prior `initialize` handshake and never
        // initializes an un-handshaked session on its own.
        if !has_id {
            return None;
        }

        let response = match method {
            "initialize" => {
                self.initialized = true;
                Ok(json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {},
                        "resources": {}
                    },
                    "serverInfo": {
                        "name": "exact-agent-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }))
            }
            "ping" => Ok(json!({})),
            _ if !self.initialized => Err((-32002, "session not initialized".to_string())),
            "tools/list" => Ok(json!({
                "tools": mcp_progressive_tools()
            })),
            "resources/list" => Ok(json!({
                "resources": [
                    {
                        "uri": "exact://manifest",
                        "name": "Agent Manifest",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "exact://routes",
                        "name": "App Routes",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "exact://context",
                        "name": "Active App Context",
                        "mimeType": "application/json"
                    }
                ]
            })),
            "resources/read" => self.handle_resource_read(&params),
            "tools/call" => self.handle_tool_call(&params),
            _ => Err((-32601, format!("unknown method `{method}`"))),
        };

        Some(match response {
            Ok(result) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            })
            .to_string(),
            Err((code, message)) => jsonrpc_error(id, code, &message),
        })
    }

    pub(crate) fn charge_call(&mut self, operation: &str, kind: &str) -> Result<(), Value> {
        if self.usage.calls >= self.budget.max_calls {
            let detail = budget_exceeded_detail(
                "max_calls",
                self.usage.calls,
                self.budget.max_calls,
                1,
                false,
            );
            self.record_audit(
                operation,
                kind,
                "session_budget_exceeded",
                false,
                None,
                0,
                0,
                0,
                None,
            );
            return Err(detail);
        }
        self.usage.calls = self.usage.calls.saturating_add(1);
        Ok(())
    }

    fn handle_resource_read(&mut self, params: &Value) -> Result<Value, (i32, String)> {
        let uri_label = params
            .as_object()
            .and_then(|o| o.get("uri"))
            .and_then(Value::as_str)
            .unwrap_or("<invalid>");
        if self.charge_call(uri_label, "resources/read").is_err() {
            return Err((
                -32002,
                format!(
                    "session_budget_exceeded: max_calls ({}/{})",
                    self.usage.calls, self.budget.max_calls
                ),
            ));
        }
        let Some(uri) = params
            .as_object()
            .and_then(|o| o.get("uri"))
            .and_then(Value::as_str)
        else {
            return Err((-32602, "resources/read requires string `uri`".into()));
        };
        let text = match uri {
            "exact://manifest" => serde_json::to_string(&self.manifest.to_json())
                .map_err(|e| (-32603, format!("serialize manifest: {e}")))?,
            "exact://routes" => serde_json::to_string(&json!({
                "routes": self.manifest.routes.iter().map(|r| r.to_json()).collect::<Vec<_>>(),
                "query_params": self.manifest.query_params,
            }))
            .map_err(|e| (-32603, format!("serialize routes: {e}")))?,
            "exact://context" => {
                let payload = context_payload(self.context.as_ref(), self.commit_epoch);
                let serialized = serde_json::to_string(&payload)
                    .map_err(|e| (-32603, format!("serialize context: {e}")))?;
                if serialized.len() > MAX_CONTEXT_BYTES {
                    return Err((
                        -32603,
                        format!("context exceeds {MAX_CONTEXT_BYTES} byte limit"),
                    ));
                }
                serialized
            }
            _ => return Err((-32002, format!("unknown resource URI `{uri}`"))),
        };
        Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": text
            }]
        }))
    }

    pub(crate) fn record_audit(
        &mut self,
        operation: &str,
        kind: &str,
        outcome: &str,
        committed: bool,
        receipt: Option<String>,
        read_count: usize,
        changed_rows: usize,
        changed_fields: usize,
        handoff_url: Option<String>,
    ) {
        self.audit_seq += 1;
        let entry = AuditEntry {
            seq: self.audit_seq,
            delegate_id: self.delegate_id.clone(),
            operation: operation.to_string(),
            kind: kind.to_string(),
            outcome: outcome.to_string(),
            committed,
            receipt,
            read_count,
            changed_rows,
            changed_fields,
            handoff_url,
        };
        if self.audit_log.len() == AUDIT_CAP {
            self.audit_log.pop_front();
        }
        self.audit_log.push_back(entry.clone());
        if committed {
            if self.commit_audit_log.len() == COMMIT_AUDIT_CAP {
                self.commit_audit_log.pop_front();
            }
            self.commit_audit_log.push_back(entry);
        }
    }

    pub(crate) fn is_redacted(&self, collection: u16, field: u32) -> bool {
        self.redacted_fields.contains(&(collection, field))
    }
}

pub(crate) fn budget_exceeded_detail(
    dimension: &str,
    used: u64,
    limit: u64,
    requested: u64,
    recoverable: bool,
) -> Value {
    json!({
        "dimension": dimension,
        "used": used,
        "limit": limit,
        "remaining": limit.saturating_sub(used),
        "requested": requested,
        "recoverable": recoverable,
    })
}

fn context_payload(context: Option<&ContextSnapshot>, commit_epoch: u64) -> Value {
    match context {
        Some(ctx) => json!({
            "available": true,
            "active_route": ctx.active_route,
            "query_params": ctx.query_params,
            "selection": ctx.selection,
            "commit_epoch": commit_epoch,
        }),
        None => json!({
            "available": false,
            "active_route": Value::Null,
            "query_params": {},
            "selection": [],
            "commit_epoch": commit_epoch,
        }),
    }
}

fn validate_context_snapshot(
    ctx: &ContextSnapshot,
    manifest: &AgentManifest,
    commit_epoch: u64,
) -> Result<(), ContextError> {
    let route = ctx.active_route.as_str();
    if !route.starts_with('/')
        || route.starts_with("//")
        || route.contains("//")
        || route.contains('?')
        || route.contains('#')
        || route.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(ContextError::InvalidRoute(format!(
            "`{route}` must be a normalized path starting with a single `/`"
        )));
    }
    for seg in route.split('/').skip(1) {
        if seg == "." || seg == ".." {
            return Err(ContextError::InvalidRoute(format!(
                "`{route}` contains dot segment `{seg}`"
            )));
        }
    }
    if !manifest.routes.is_empty()
        && !manifest
            .routes
            .iter()
            .any(|r| route_matches_pattern(route, &r.pattern))
    {
        return Err(ContextError::InvalidRoute(format!(
            "`{route}` does not match any route declared in manifest.routes"
        )));
    }
    if ctx.query_params.len() > MAX_CONTEXT_QUERY_PARAMS {
        return Err(ContextError::TooManyQueryParams {
            found: ctx.query_params.len(),
            limit: MAX_CONTEXT_QUERY_PARAMS,
        });
    }
    for (k, v) in &ctx.query_params {
        if k.is_empty()
            || k.len() > MAX_CONTEXT_ENTRY_BYTES
            || v.len() > MAX_CONTEXT_ENTRY_BYTES
            || k.bytes().any(|b| b < 0x20 || b == 0x7f)
            || v.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(ContextError::InvalidEntry(format!(
                "query parameter `{k}` violates length or control-byte bounds"
            )));
        }
    }
    if ctx.selection.len() > MAX_CONTEXT_SELECTION {
        return Err(ContextError::TooManySelectionItems {
            found: ctx.selection.len(),
            limit: MAX_CONTEXT_SELECTION,
        });
    }
    for entry in &ctx.selection {
        if entry.is_empty()
            || entry.len() > MAX_CONTEXT_ENTRY_BYTES
            || entry.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(ContextError::InvalidEntry(
                "selection entry violates non-empty, length, or control-byte bounds".into(),
            ));
        }
    }
    let bytes = serde_json::to_string(&context_payload(Some(ctx), commit_epoch))
        .map_or(usize::MAX, |s| s.len());
    if bytes > MAX_CONTEXT_BYTES {
        return Err(ContextError::TooLarge {
            bytes,
            limit: MAX_CONTEXT_BYTES,
        });
    }
    Ok(())
}

fn route_matches_pattern(concrete: &str, pattern: &str) -> bool {
    if concrete == "/" && pattern == "/" {
        return true;
    }
    let c_segs: Vec<&str> = concrete.trim_start_matches('/').split('/').collect();
    let p_segs: Vec<&str> = pattern.trim_start_matches('/').split('/').collect();
    if c_segs.len() != p_segs.len() {
        return false;
    }
    c_segs.iter().zip(&p_segs).all(|(c, p)| {
        if let Some(param) = p.strip_prefix(':') {
            !param.is_empty() && !c.is_empty()
        } else {
            c == p
        }
    })
}

fn validate_handoff_route(
    route: &str,
    params: &BTreeSet<&str>,
    manifest: &AgentManifest,
) -> Result<(), RegisterError> {
    if !route.starts_with('/')
        || route.starts_with("//")
        || route.contains("//")
        || route.contains('?')
        || route.contains('#')
        || route.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(RegisterError::InvalidHandoffRoute(format!(
            "`{route}` must be a clean normalized path starting with a single `/`"
        )));
    }
    for seg in route.split('/').skip(1) {
        if seg == "." || seg == ".." {
            return Err(RegisterError::InvalidHandoffRoute(format!(
                "`{route}` contains dot segment `{seg}`"
            )));
        }
        if let Some(name) = seg.strip_prefix(':') {
            if name.is_empty() || !params.contains(name) {
                return Err(RegisterError::InvalidHandoffRoute(format!(
                    "route parameter `:{name}` is not declared in operation param_names"
                )));
            }
        }
    }
    if !manifest.routes.is_empty() && !manifest.routes.iter().any(|r| r.pattern == route) {
        return Err(RegisterError::InvalidHandoffRoute(format!(
            "`{route}` is not declared in manifest.routes"
        )));
    }
    Ok(())
}

pub(crate) fn drain_to_newline<R: BufRead>(reader: &mut R) -> io::Result<()> {
    let mut chunk = [0u8; 4096];
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let n = available.len().min(chunk.len());
        chunk[..n].copy_from_slice(&available[..n]);
        reader.consume(n);
    }
}

pub(crate) fn jsonrpc_result(id: Value, result: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string()
}

pub(crate) fn jsonrpc_error(id: Value, code: i32, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
    .to_string()
}
