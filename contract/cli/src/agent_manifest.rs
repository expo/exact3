//! Build-time agent capability manifest and deterministic multi-platform tool projections
//! derived from a compiled [`exact_plan::Plan`] (LLP 1213.001).

use std::collections::{BTreeMap, BTreeSet};

use exact_plan::{ActivatePolicy, Plan, RenderPolicy, TypeKind, TypesId};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const MANIFEST_DOMAIN: &[u8] = b"exact3.agent.manifest.v1\0";
const DEFAULT_DOORS: [&str; 3] = ["apple", "android", "web"];

/// Canonical build-time agent capability manifest derived from one [`Plan`] (LLP 1213.001 D1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentManifest {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Application identifier from the compiled plan header.
    pub app_id: String,
    /// Domain-separated SHA-256 hex digest of the canonical manifest body.
    pub manifest_digest: String,
    /// Navigable non-`notfound` URL routes (`P10`).
    pub routes: Vec<RouteEntry>,
    /// App-wide sorted unique query parameter names.
    pub query_params: Vec<String>,
    /// Named record shapes serialized as strict JSON Schema.
    pub shapes: Vec<ShapeEntry>,
    /// Explicitly declared Contract `tool` entries (never undeclared component actions).
    pub tools: Vec<ToolEntry>,
}

/// One navigable URL route in an [`AgentManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteEntry {
    /// Declared route name.
    pub name: String,
    /// Declared URL pattern (for example, `"/notes/:id"`).
    pub pattern: String,
    /// RFC 6570 URL template including path parameters and app-wide query parameters.
    pub url_template: String,
    /// Ordered `:param` names extracted from `pattern`.
    pub path_params: Vec<String>,
    /// Parent route name, when nested.
    pub parent: Option<String>,
    /// Whether this route is a tab root.
    pub tab: bool,
    /// `RenderPolicy` spelling from `plan/tables/format.json`.
    pub render: String,
    /// `ActivatePolicy` spelling from `plan/tables/format.json`.
    pub activate: String,
}

/// One named record shape in an [`AgentManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapeEntry {
    /// Shape name.
    pub name: String,
    /// Strict JSON Schema (`additionalProperties: false`).
    pub schema: Value,
}

/// Agent safety and content annotations for a declared tool (LLP 1213.001 D1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolAnnotations {
    /// True when `consequence == "reads"` and the tool action's reach sends no mutations.
    pub read_only_hint: bool,
    /// True for `destroys` and any `writes` tool that is not both `additive` and `closed`.
    pub consequential_hint: bool,
    /// True when the tool's return type contains any free-form string leaf.
    pub untrusted_content_hint: bool,
}

/// One declared Contract `tool` row in an [`AgentManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolEntry {
    /// Declared tool name.
    pub name: String,
    /// Display title (`face.title` when present and non-empty, else `name`).
    pub title: String,
    /// Author description read by callers to select the tool.
    pub description: String,
    /// Consequence word (`"reads"`, `"writes"`, or `"destroys"`).
    pub consequence: String,
    /// Whether the tool declares `additive`.
    pub additive: bool,
    /// Whether the tool declares `idempotent`.
    pub idempotent: bool,
    /// Whether the tool declares `closed`.
    pub closed: bool,
    /// Whether the tool carries an `available when` guard derive.
    pub has_available_guard: bool,
    /// Whether the tool carries a `fails when` guard derive.
    pub has_fails_guard: bool,
    /// Strict JSON Schema for the tool's input object.
    pub input_schema: Value,
    /// Optional `intents.entities` kind declared per parameter in `face.parameters`.
    pub parameter_entities: BTreeMap<String, String>,
    /// Strict JSON Schema for the tool execution envelope.
    pub output_schema: Value,
    /// Safety and content annotations aligned with `host/web-js/calls.js`.
    pub annotations: ToolAnnotations,
    /// Doors this tool projects onto (`apple`, `android`, `web`), empty when unfaced.
    pub doors: Vec<String>,
    /// Recomputed canonical SHA-256 face digest when faced.
    pub face_digest: Option<String>,
}

impl RouteEntry {
    /// Serialize this route entry to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "pattern": self.pattern,
            "url_template": self.url_template,
            "path_params": self.path_params,
            "parent": self.parent,
            "tab": self.tab,
            "render": self.render,
            "activate": self.activate,
        })
    }
}

impl ShapeEntry {
    /// Serialize this shape entry to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "schema": self.schema,
        })
    }
}

impl ToolAnnotations {
    /// Serialize tool annotations to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "read_only_hint": self.read_only_hint,
            "consequential_hint": self.consequential_hint,
            "untrusted_content_hint": self.untrusted_content_hint,
        })
    }
}

impl ToolEntry {
    /// Serialize this tool entry to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "consequence": self.consequence,
            "additive": self.additive,
            "idempotent": self.idempotent,
            "closed": self.closed,
            "has_available_guard": self.has_available_guard,
            "has_fails_guard": self.has_fails_guard,
            "input_schema": self.input_schema,
            "parameter_entities": self.parameter_entities,
            "output_schema": self.output_schema,
            "annotations": self.annotations.to_json(),
            "doors": self.doors,
            "face_digest": self.face_digest,
        })
    }
}

impl AgentManifest {
    /// Serialize this manifest to canonical JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "schema_version": self.schema_version,
            "app_id": self.app_id,
            "manifest_digest": self.manifest_digest,
            "routes": self.routes.iter().map(RouteEntry::to_json).collect::<Vec<_>>(),
            "query_params": self.query_params,
            "shapes": self.shapes.iter().map(ShapeEntry::to_json).collect::<Vec<_>>(),
            "tools": self.tools.iter().map(ToolEntry::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Derive the canonical build-time [`AgentManifest`] from a compiled [`Plan`] (LLP 1213.001 D1).
///
/// Fails closed if any tool carries malformed `face` JSON or a pre-stamped `face.digest` that
/// disagrees with [`crate::faces::face_digest`].
pub fn agent_manifest(plan: &Plan) -> Result<AgentManifest, String> {
    let mut query_params: Vec<String> = plan
        .query_params
        .iter()
        .map(|row| plan.str(row.name).to_string())
        .collect();
    query_params.sort();
    query_params.dedup();

    let routes: Vec<RouteEntry> = plan
        .routes
        .iter()
        .filter(|r| !r.notfound)
        .map(|r| {
            let pattern = plan.str(r.pattern).to_string();
            let path_params: Vec<String> = pattern
                .split('/')
                .filter_map(|seg| seg.strip_prefix(':').map(str::to_string))
                .collect();
            let url_template = rfc6570_template(&pattern, &query_params);
            RouteEntry {
                name: plan.str(r.name).to_string(),
                pattern,
                url_template,
                path_params,
                parent: r
                    .parent
                    .map(|p| plan.str(plan.routes[p.0 as usize].name).to_string()),
                tab: r.tab,
                render: render_policy_str(r.render).to_string(),
                activate: activate_policy_str(r.activate).to_string(),
            }
        })
        .collect();

    let mut shapes_by_name: BTreeMap<String, Value> = BTreeMap::new();
    for (idx, row) in plan.types.iter().enumerate() {
        if row.kind == TypeKind::Record {
            let name = plan.str(row.name);
            if !name.is_empty() {
                shapes_by_name
                    .entry(name.to_string())
                    .or_insert_with(|| type_schema(plan, TypesId(idx as u32), None));
            }
        }
    }
    let shapes: Vec<ShapeEntry> = shapes_by_name
        .into_iter()
        .map(|(name, schema)| ShapeEntry { name, schema })
        .collect();

    let mut tools = Vec::with_capacity(plan.tools.len());
    for (i, row) in plan.tools.iter().enumerate() {
        let name = plan.str(row.name).to_string();
        let description = plan.str(row.description).to_string();
        let consequence = plan.str(row.consequence).to_string();
        let face_raw = plan.str(row.face);
        let face: Option<Value> = if face_raw.is_empty() {
            None
        } else {
            let parsed: Value = serde_json::from_str(face_raw)
                .map_err(|e| format!("tool `{name}` has malformed face JSON: {e}"))?;
            if !parsed.is_object() {
                return Err(format!("tool `{name}` face must be a JSON object"));
            }
            Some(parsed)
        };

        let face_digest = if let Some(face_val) = &face {
            let computed = crate::faces::face_digest(plan, i, face_val);
            if let Some(raw_digest) = face_val.get("digest") {
                let Some(stamped) = raw_digest.as_str() else {
                    return Err(format!("tool `{name}` face `digest` must be a string"));
                };
                if stamped != computed {
                    return Err(format!(
                        "tool `{name}` face digest mismatch: stamped `{stamped}`, expected `{computed}`"
                    ));
                }
            }
            Some(computed)
        } else {
            None
        };

        let title = face
            .as_ref()
            .and_then(|f| f.get("title").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| name.clone());

        let doors: Vec<String> = match &face {
            None => Vec::new(),
            Some(f) => match f.get("doors").and_then(Value::as_array) {
                Some(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                None if consequence == "destroys" => vec!["apple".to_string()],
                None => DEFAULT_DOORS.iter().map(|s| (*s).to_string()).collect(),
            },
        };

        let face_params = face
            .as_ref()
            .and_then(|f| f.get("parameters").and_then(Value::as_object));
        let action = plan.action(row.action);
        let mut properties = Map::new();
        let mut required = Vec::new();
        let mut parameter_entities = BTreeMap::new();
        for param_id in action.params.iter() {
            let param = plan.param(param_id);
            let pname = plan.str(param.name).to_string();
            let pface = face_params.and_then(|m| m.get(&pname));
            if let Some(entity) = pface
                .and_then(|pf| pf.get("entity"))
                .and_then(Value::as_str)
            {
                parameter_entities.insert(pname.clone(), entity.to_string());
            }
            properties.insert(pname.clone(), type_schema(plan, param.ty, pface));
            required.push(Value::String(pname));
        }
        let input_schema = json!({
            "type": "object",
            "properties": Value::Object(properties),
            "required": required,
            "additionalProperties": false,
        });

        let returns_ty = row.returns.map(|d| plan.derives[d.0 as usize].ty);
        let output_schema = tool_output_schema(plan, returns_ty);
        let sends = exact_runner::tools::sends(plan, i);
        let annotations = ToolAnnotations {
            read_only_hint: consequence == "reads" && !sends,
            consequential_hint: consequence == "destroys"
                || (consequence == "writes" && !(row.additive && row.closed)),
            untrusted_content_hint: returns_ty
                .is_some_and(|ty| contains_untrusted_string(plan, ty, &mut BTreeSet::new())),
        };

        tools.push(ToolEntry {
            name,
            title,
            description,
            consequence,
            additive: row.additive,
            idempotent: row.idempotent,
            closed: row.closed,
            has_available_guard: row.available.is_some(),
            has_fails_guard: row.fails.is_some(),
            input_schema,
            parameter_entities,
            output_schema,
            annotations,
            doors,
            face_digest,
        });
    }

    let mut manifest = AgentManifest {
        schema_version: 1,
        app_id: plan.app_id.clone(),
        manifest_digest: String::new(),
        routes,
        query_params,
        shapes,
        tools,
    };
    manifest.manifest_digest = compute_manifest_digest(&manifest);
    Ok(manifest)
}

/// Filter an [`AgentManifest`] to the public web sidecar subset (`.well-known/exact-agent.json`):
/// routes, query params, web-doored non-`destroys` tools, and shapes transitively referenced by
/// those tools (LLP 1213.001 D2).
pub fn public_web_manifest(manifest: &AgentManifest) -> AgentManifest {
    let tools: Vec<ToolEntry> = manifest
        .tools
        .iter()
        .filter(|t| is_webmcp_eligible(t))
        .cloned()
        .collect();

    let mut referenced = BTreeSet::new();
    for tool in &tools {
        collect_schema_titles(&tool.input_schema, &mut referenced);
        collect_schema_titles(&tool.output_schema, &mut referenced);
    }
    let shapes_map: BTreeMap<&str, &ShapeEntry> = manifest
        .shapes
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();
    let mut queue: Vec<String> = referenced.iter().cloned().collect();
    while let Some(name) = queue.pop() {
        if let Some(shape) = shapes_map.get(name.as_str()) {
            let mut nested = BTreeSet::new();
            collect_schema_titles(&shape.schema, &mut nested);
            for child in nested {
                if referenced.insert(child.clone()) {
                    queue.push(child);
                }
            }
        }
    }
    let shapes: Vec<ShapeEntry> = manifest
        .shapes
        .iter()
        .filter(|s| referenced.contains(&s.name))
        .cloned()
        .collect();

    let mut out = AgentManifest {
        schema_version: manifest.schema_version,
        app_id: manifest.app_id.clone(),
        manifest_digest: String::new(),
        routes: manifest.routes.clone(),
        query_params: manifest.query_params.clone(),
        shapes,
        tools,
    };
    out.manifest_digest = compute_manifest_digest(&out);
    out
}

/// Single-source 5-tool progressive MCP front-door table (`P15`, LLP 1213.001 D2, LLP 1216.001 D1).
pub fn mcp_progressive_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "describe",
            "description": "Inspect routes, shapes, queries, or declared operation schemas with bounded item pagination.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["overview", "routes", "shapes", "operations", "operation", "queries"]
                    },
                    "name": { "type": "string" },
                    "offset": { "type": "integer", "minimum": 0 },
                    "max_bytes": { "type": "integer", "minimum": 256, "maximum": 32768 }
                },
                "required": ["scope"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "probe",
            "description": "Evaluate candidate operations against the current snapshot without side effects to inspect live affordances and refusal codes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "candidates": {
                        "type": "array",
                        "maxItems": 32,
                        "items": {
                            "type": "object",
                            "properties": {
                                "operation": { "type": "string" },
                                "args": { "type": "object" }
                            },
                            "required": ["operation", "args"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["candidates"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "dry_run",
            "description": "Simulate one declared operation against the current snapshot and return before/after field diffs and a hash-bound commit receipt.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "operation": { "type": "string" },
                    "args": { "type": "object" }
                },
                "required": ["operation", "args"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "invoke",
            "description": "Execute one declared operation under the session delegation policy, verifying any required commit receipt before committing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "operation": { "type": "string" },
                    "args": { "type": "object" },
                    "receipt": { "type": "string", "minLength": 64, "maxLength": 64 }
                },
                "required": ["operation", "args"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "query",
            "description": "Execute a declared read-only query within delegation policy and byte bounds, returning typed paginated rows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "args": { "type": "object" },
                    "cursor": { "type": "string", "maxLength": 1024 },
                    "max_bytes": { "type": "integer", "minimum": 256, "maximum": 32768 }
                },
                "required": ["query", "args"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
    ]
}

/// Project an [`AgentManifest`] onto the constant-size progressive MCP catalog (LLP 1213.001 D2,
/// LLP 1216.001 D1).
pub fn project_mcp_progressive(manifest: &AgentManifest) -> Value {
    json!({
        "tools": mcp_progressive_tools(),
        "resources": ["exact://manifest", "exact://routes", "exact://context"],
        "summary": {
            "app_id": manifest.app_id,
            "manifest_digest": manifest.manifest_digest,
            "route_count": manifest.routes.len(),
            "tool_count": manifest.tools.len(),
            "shape_count": manifest.shapes.len(),
        }
    })
}

/// Project web-doored non-`destroys` tools onto WebMCP `registerTool` descriptors plus separated
/// `faceDigest` (LLP 1213.001 D2).
pub fn project_webmcp(manifest: &AgentManifest) -> Vec<Value> {
    manifest
        .tools
        .iter()
        .filter(|t| is_webmcp_eligible(t))
        .map(|t| {
            json!({
                "tool": {
                    "name": t.name,
                    "title": t.title,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                    "outputSchema": t.output_schema,
                    "annotations": {
                        "readOnlyHint": t.annotations.read_only_hint,
                        "consequentialHint": t.annotations.consequential_hint,
                        "untrustedContentHint": t.annotations.untrusted_content_hint,
                    },
                },
                "faceDigest": t.face_digest,
            })
        })
        .collect()
}

/// Project Apple-doored tools onto App Intents descriptors (LLP 1213.001 D2).
pub fn project_apple_intents(manifest: &AgentManifest) -> Vec<Value> {
    manifest
        .tools
        .iter()
        .filter(|t| t.doors.iter().any(|d| d == "apple"))
        .map(|t| {
            let identifier = if manifest.app_id.is_empty() {
                t.name.clone()
            } else {
                format!("{}.{}", manifest.app_id, t.name)
            };
            json!({
                "identifier": identifier,
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "consequence": t.consequence,
                "requiresConfirmation": t.annotations.consequential_hint,
                "parameters": t.input_schema,
                "parameterEntities": t.parameter_entities,
                "outputSchema": t.output_schema,
                "faceDigest": t.face_digest,
            })
        })
        .collect()
}

/// Project Android-doored non-`destroys` tools onto AppFunctions descriptors (LLP 1213.001 D2).
pub fn project_android_appfunctions(manifest: &AgentManifest) -> Vec<Value> {
    manifest
        .tools
        .iter()
        .filter(|t| t.doors.iter().any(|d| d == "android") && t.consequence != "destroys")
        .map(|t| {
            let function_id = if manifest.app_id.is_empty() {
                t.name.clone()
            } else {
                format!("{}:{}", manifest.app_id, t.name)
            };
            json!({
                "functionId": function_id,
                "name": t.name,
                "description": t.description,
                "isReadOnly": t.annotations.read_only_hint,
                "inputSchema": t.input_schema,
                "parameterEntities": t.parameter_entities,
                "outputSchema": t.output_schema,
                "faceDigest": t.face_digest,
            })
        })
        .collect()
}

fn is_webmcp_eligible(tool: &ToolEntry) -> bool {
    tool.doors.iter().any(|d| d == "web")
        && tool.consequence != "destroys"
        && tool.name.chars().count() <= 128
        && !tool.description.trim().is_empty()
}

fn rfc6570_template(pattern: &str, query_params: &[String]) -> String {
    let mut out = String::with_capacity(pattern.len() + 16);
    for (idx, seg) in pattern.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        if let Some(param) = seg.strip_prefix(':') {
            out.push('{');
            out.push_str(param);
            out.push('}');
        } else {
            out.push_str(seg);
        }
    }
    if !query_params.is_empty() {
        out.push_str("{?");
        out.push_str(&query_params.join(","));
        out.push('}');
    }
    out
}

fn render_policy_str(policy: RenderPolicy) -> &'static str {
    match policy {
        RenderPolicy::Client => "client",
        RenderPolicy::Build => "build",
        RenderPolicy::Cached => "cached",
        RenderPolicy::Request => "request",
    }
}

fn activate_policy_str(policy: ActivatePolicy) -> &'static str {
    match policy {
        ActivatePolicy::Inferred => "inferred",
        ActivatePolicy::Idle => "idle",
        ActivatePolicy::Never => "never",
        ActivatePolicy::Interaction => "interaction",
    }
}

fn type_schema(plan: &Plan, ty: TypesId, face: Option<&Value>) -> Value {
    let row = &plan.types[ty.0 as usize];
    let mut obj = Map::new();
    if let Some(f) = face {
        if let Some(title) = f.get("title").and_then(Value::as_str) {
            if !title.is_empty() {
                obj.insert("title".into(), Value::String(title.to_string()));
            }
        }
        if let Some(desc) = f.get("description").and_then(Value::as_str) {
            if !desc.is_empty() {
                obj.insert("description".into(), Value::String(desc.to_string()));
            }
        }
    }
    match row.kind {
        TypeKind::Number | TypeKind::Float => {
            let integer = face
                .and_then(|f| f.get("type").and_then(Value::as_str))
                .is_some_and(|t| t == "integer");
            obj.insert(
                "type".into(),
                Value::String(if integer { "integer" } else { "number" }.into()),
            );
        }
        TypeKind::Int => {
            obj.insert("type".into(), Value::String("integer".into()));
        }
        TypeKind::Bool => {
            obj.insert("type".into(), Value::String("boolean".into()));
        }
        TypeKind::String => {
            obj.insert("type".into(), Value::String("string".into()));
            if row.fields.len > 0 {
                let start = row.fields.start as usize;
                let members: Vec<Value> = plan.fields[start..start + row.fields.len as usize]
                    .iter()
                    .map(|f| Value::String(plan.str(f.name).to_string()))
                    .collect();
                obj.insert("enum".into(), Value::Array(members));
            }
        }
        TypeKind::Unit => {
            obj.insert("type".into(), Value::String("null".into()));
        }
        TypeKind::Option => {
            let inner = row
                .elem
                .map_or_else(|| json!({"type": "null"}), |e| type_schema(plan, e, None));
            obj.insert("anyOf".into(), json!([inner, {"type": "null"}]));
        }
        TypeKind::List => {
            let items = row
                .elem
                .map_or_else(|| json!({"type": "null"}), |e| type_schema(plan, e, None));
            obj.insert("type".into(), Value::String("array".into()));
            obj.insert("items".into(), items);
            if let Some(max) = plan.list_maximum(ty) {
                obj.insert("maxItems".into(), json!(max.get()));
            }
        }
        TypeKind::Record => {
            let name = plan.str(row.name);
            if !name.is_empty() && !obj.contains_key("title") {
                obj.insert("title".into(), Value::String(name.to_string()));
            }
            let start = row.fields.start as usize;
            let mut props = Map::new();
            let mut req = Vec::new();
            for field in &plan.fields[start..start + row.fields.len as usize] {
                let fname = plan.str(field.name).to_string();
                props.insert(fname.clone(), type_schema(plan, field.ty, None));
                req.push(Value::String(fname));
            }
            obj.insert("type".into(), Value::String("object".into()));
            obj.insert("properties".into(), Value::Object(props));
            obj.insert("required".into(), Value::Array(req));
            obj.insert("additionalProperties".into(), Value::Bool(false));
        }
    }
    Value::Object(obj)
}

fn tool_output_schema(plan: &Plan, returns: Option<TypesId>) -> Value {
    let value_schema = match returns {
        Some(ty) => json!({
            "anyOf": [type_schema(plan, ty, None), { "type": "null" }],
            "description": "What the tool returns; null when refused."
        }),
        None => json!({ "type": "null" }),
    };
    json!({
        "type": "object",
        "properties": {
            "outcome": {
                "type": "string",
                "enum": ["ok", "failed", "superseded", "timeout", "interrupted", "refused"]
            },
            "certainty": {
                "type": "string",
                "enum": ["none", "applied", "uncertain"]
            },
            "reason": { "type": "string" },
            "stale": { "type": "boolean" },
            "skipped": { "type": "array", "items": { "type": "string" } },
            "value": value_schema,
            "message": { "type": "string" }
        },
        "required": ["outcome", "certainty", "reason", "stale", "skipped", "value", "message"],
        "additionalProperties": false
    })
}

fn contains_untrusted_string(plan: &Plan, ty: TypesId, seen: &mut BTreeSet<u32>) -> bool {
    if !seen.insert(ty.0) {
        return false;
    }
    let row = &plan.types[ty.0 as usize];
    match row.kind {
        TypeKind::String => row.fields.len == 0,
        TypeKind::Option | TypeKind::List => row
            .elem
            .is_some_and(|e| contains_untrusted_string(plan, e, seen)),
        TypeKind::Record => {
            let start = row.fields.start as usize;
            plan.fields[start..start + row.fields.len as usize]
                .iter()
                .any(|f| contains_untrusted_string(plan, f.ty, seen))
        }
        TypeKind::Number | TypeKind::Int | TypeKind::Float | TypeKind::Bool | TypeKind::Unit => {
            false
        }
    }
}

fn collect_schema_titles(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("object") {
                if let Some(title) = map.get("title").and_then(Value::as_str) {
                    if !title.is_empty() {
                        out.insert(title.to_string());
                    }
                }
            }
            for child in map.values() {
                collect_schema_titles(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_schema_titles(item, out);
            }
        }
        _ => {}
    }
}

fn compute_manifest_digest(manifest: &AgentManifest) -> String {
    let body = json!({
        "schema_version": manifest.schema_version,
        "app_id": manifest.app_id,
        "routes": manifest.routes.iter().map(RouteEntry::to_json).collect::<Vec<_>>(),
        "query_params": manifest.query_params,
        "shapes": manifest.shapes.iter().map(ShapeEntry::to_json).collect::<Vec<_>>(),
        "tools": manifest.tools.iter().map(ToolEntry::to_json).collect::<Vec<_>>(),
    });
    let mut hasher = Sha256::new();
    hasher.update(MANIFEST_DOMAIN);
    hasher.update(canonical_json(&body).as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let inner: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical_json(&map[k])))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => other.to_string(),
    }
}
