//! Progressive-discovery MCP tool dispatcher (`describe`, `probe`, `dry_run`, `invoke`, `query`)
//! and shared value/URL helpers (LLP 1213.002, LLP 1216.000, LLP 1216.001).

use exact_operation::form::Type;
use exact_operation::{
    dry_run_authorized_with_nonce, probe_affordances_with_nonce, Affordance, Candidate,
    CommitReceipt, DelegationDenial, EffectClass, Evaluation, ProbeEntry, Value as OpValue,
    Verdict,
};
use serde_json::{json, Map, Value};

use crate::query::describe_query;
use crate::{McpSession, OperationHost, OwnedValue, RegisteredOperation, MAX_PROBE_CANDIDATES};

pub(crate) const DEFAULT_PAGE_BYTES: usize = 8_192;
pub(crate) const MIN_PAGE_BYTES: usize = 256;
pub(crate) const MAX_PAGE_BYTES: usize = 32_768;

pub(crate) enum OwnedArg {
    Text(String),
    Int(i64),
    Bool(bool),
}

impl OwnedArg {
    pub(crate) fn as_op(&self) -> OpValue<'_> {
        match self {
            Self::Text(s) => OpValue::Text(s.as_str()),
            Self::Int(n) => OpValue::Int(*n),
            Self::Bool(b) => OpValue::Bool(*b),
        }
    }

    pub(crate) fn to_owned_value(&self) -> OwnedValue {
        match self {
            Self::Text(s) => OwnedValue::Text(s.clone()),
            Self::Int(n) => OwnedValue::Int(*n),
            Self::Bool(b) => OwnedValue::Bool(*b),
        }
    }

    pub(crate) fn as_route_segment(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Int(n) => n.to_string(),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        }
    }
}

impl<H: OperationHost> McpSession<H> {
    pub(crate) fn handle_tool_call(&mut self, params: &Value) -> Result<Value, (i32, String)> {
        let tool_label = params
            .as_object()
            .and_then(|o| o.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("<invalid>");
        if let Err(detail) = self.charge_call(tool_label, "tools/call") {
            let payload = json!({
                "ok": false,
                "committed": false,
                "tool": tool_label,
                "denial": "session_budget_exceeded",
                "detail": detail,
            });
            let text = serde_json::to_string(&payload)
                .map_err(|e| (-32603, format!("serialize tool result: {e}")))?;
            return Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": payload,
                "isError": true
            }));
        }

        let Some(obj) = params.as_object() else {
            return Err((-32602, "tools/call requires an object params".into()));
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            return Err((-32602, "tools/call requires string `name`".into()));
        };
        let args = match obj.get("arguments") {
            Some(Value::Object(map)) => map,
            None => return Err((-32602, "tools/call requires object `arguments`".into())),
            _ => return Err((-32602, "tools/call `arguments` must be an object".into())),
        };

        let (payload, is_error) = match name {
            "describe" => self.tool_describe(args)?,
            "probe" => self.tool_probe(args)?,
            "dry_run" => self.tool_dry_run(args)?,
            "invoke" => self.tool_invoke(args)?,
            "query" => self.tool_query(args)?,
            _ => return Err((-32602, format!("unknown tool `{name}`"))),
        };
        let text = serde_json::to_string(&payload)
            .map_err(|e| (-32603, format!("serialize tool result: {e}")))?;
        Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": payload,
            "isError": is_error
        }))
    }

    fn tool_describe(&self, args: &Map<String, Value>) -> Result<(Value, bool), (i32, String)> {
        reject_unknown_keys(args, &["scope", "name", "offset", "max_bytes"])?;
        let scope = args
            .get("scope")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "describe requires string `scope`".to_string()))?;
        let name = match args.get("name") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Err((-32602, "describe `name` must be a string".into())),
        };
        let offset = match args.get("offset") {
            None => 0usize,
            Some(v) => {
                let raw = v.as_u64().ok_or_else(|| {
                    (
                        -32602,
                        "describe `offset` must be a non-negative integer".into(),
                    )
                })?;
                usize::try_from(raw).unwrap_or(usize::MAX)
            }
        };
        let max_bytes = parse_max_bytes(args.get("max_bytes"), "describe")?;

        match scope {
            "overview" => Ok((
                json!({
                    "scope": "overview",
                    "app_id": self.manifest.app_id,
                    "manifest_digest": self.manifest.manifest_digest,
                    "routes": self.manifest.routes.len(),
                    "shapes": self.manifest.shapes.len(),
                    "tools": self.manifest.tools.len(),
                    "operations": self.operations.len(),
                    "operation_names": self.operations.keys().collect::<Vec<_>>(),
                    "queries": self.queries.len(),
                    "query_names": self.queries.keys().collect::<Vec<_>>(),
                    "resources": ["exact://manifest", "exact://routes", "exact://context"],
                    "commit_epoch": self.commit_epoch,
                    "session_budget": {
                        "remaining_calls": self.budget.max_calls.saturating_sub(self.usage.calls),
                        "remaining_commits": self.budget.max_commits.saturating_sub(self.usage.commits),
                        "remaining_changed_rows": self.budget.max_total_changed_rows.saturating_sub(self.usage.changed_rows),
                        "remaining_changed_fields": self.budget.max_total_changed_fields.saturating_sub(self.usage.changed_fields),
                    },
                }),
                false,
            )),
            "routes" => {
                if let Some(target) = name {
                    return match self.manifest.routes.iter().find(|r| r.name == target) {
                        Some(route) => {
                            Ok((json!({ "scope": "routes", "item": route.to_json() }), false))
                        }
                        None => Ok((
                            json!({ "ok": false, "error": "unknown_route", "name": target }),
                            true,
                        )),
                    };
                }
                let items: Vec<Value> = self.manifest.routes.iter().map(|r| r.to_json()).collect();
                Ok(paginate_items("routes", &items, offset, max_bytes))
            }
            "shapes" => {
                if let Some(target) = name {
                    return match self.manifest.shapes.iter().find(|s| s.name == target) {
                        Some(shape) => {
                            Ok((json!({ "scope": "shapes", "item": shape.to_json() }), false))
                        }
                        None => Ok((
                            json!({ "ok": false, "error": "unknown_shape", "name": target }),
                            true,
                        )),
                    };
                }
                let items: Vec<Value> = self.manifest.shapes.iter().map(|s| s.to_json()).collect();
                Ok(paginate_items("shapes", &items, offset, max_bytes))
            }
            "operations" => {
                if let Some(target) = name {
                    return match self.operations.get(target) {
                        Some(op) => Ok((
                            json!({ "scope": "operations", "item": describe_operation(op) }),
                            false,
                        )),
                        None => Ok((
                            json!({ "ok": false, "error": "unknown_operation", "name": target }),
                            true,
                        )),
                    };
                }
                let items: Vec<Value> = self.operations.values().map(describe_operation).collect();
                Ok(paginate_items("operations", &items, offset, max_bytes))
            }
            "operation" => {
                let Some(target) = name else {
                    return Err((-32602, "describe scope `operation` requires `name`".into()));
                };
                match self.operations.get(target) {
                    Some(op) => Ok((
                        json!({ "scope": "operation", "operation": describe_operation(op) }),
                        false,
                    )),
                    None => Ok((
                        json!({ "ok": false, "error": "unknown_operation", "name": target }),
                        true,
                    )),
                }
            }
            "queries" => {
                if let Some(target) = name {
                    return match self.queries.get(target) {
                        Some(q) => Ok((
                            json!({ "scope": "queries", "item": describe_query(q) }),
                            false,
                        )),
                        None => Ok((
                            json!({ "ok": false, "error": "unknown_query", "name": target }),
                            true,
                        )),
                    };
                }
                let items: Vec<Value> = self.queries.values().map(describe_query).collect();
                Ok(paginate_items("queries", &items, offset, max_bytes))
            }
            _ => Err((-32602, format!("unknown describe scope `{scope}`"))),
        }
    }

    fn tool_probe(&mut self, args: &Map<String, Value>) -> Result<(Value, bool), (i32, String)> {
        reject_unknown_keys(args, &["candidates"])?;
        let Some(candidates_json) = args.get("candidates").and_then(Value::as_array) else {
            return Err((-32602, "probe requires array `candidates`".into()));
        };
        if candidates_json.len() > MAX_PROBE_CANDIDATES {
            return Err((
                -32602,
                format!("probe accepts at most {MAX_PROBE_CANDIDATES} candidates"),
            ));
        }

        enum ParsedCandidate<'a> {
            Ready {
                op_name: &'a str,
                op: &'a RegisteredOperation,
                owned: Vec<OwnedArg>,
            },
            Immediate(Value),
        }

        let mut parsed = Vec::with_capacity(candidates_json.len());
        for entry in candidates_json {
            let Some(entry_obj) = entry.as_object() else {
                return Err((-32602, "each probe candidate must be an object".into()));
            };
            reject_unknown_keys(entry_obj, &["operation", "args"])?;
            let Some(op_name) = entry_obj.get("operation").and_then(Value::as_str) else {
                return Err((-32602, "probe candidate requires string `operation`".into()));
            };
            let Some(op_args) = entry_obj.get("args").and_then(Value::as_object) else {
                return Err((-32602, "probe candidate requires object `args`".into()));
            };
            let Some(op) = self.operations.get(op_name) else {
                parsed.push(ParsedCandidate::Immediate(json!({
                    "operation": op_name,
                    "status": "unknown_operation"
                })));
                continue;
            };
            match decode_args(op, op_args) {
                Ok(owned) => parsed.push(ParsedCandidate::Ready { op_name, op, owned }),
                Err(msg) => parsed.push(ParsedCandidate::Immediate(json!({
                    "operation": op_name,
                    "status": "invalid_arguments",
                    "message": msg
                }))),
            }
        }

        let mut results = Vec::with_capacity(parsed.len());
        let mut denied_audits: Vec<(String, String)> = Vec::new();
        {
            let policy = self.policy.as_policy();
            let nonce = Some(self.commit_epoch);
            let forms: Vec<Option<exact_operation::form::Form<'_>>> = parsed
                .iter()
                .map(|item| match item {
                    ParsedCandidate::Ready { op, .. } => Some(op.form.form()),
                    ParsedCandidate::Immediate(_) => None,
                })
                .collect();
            let arg_vecs: Vec<Vec<OpValue<'_>>> = parsed
                .iter()
                .map(|item| match item {
                    ParsedCandidate::Ready { owned, .. } => {
                        owned.iter().map(OwnedArg::as_op).collect()
                    }
                    ParsedCandidate::Immediate(_) => Vec::new(),
                })
                .collect();
            let snapshot = self.host.snapshot();
            let mut eval = Evaluation::new();

            for ((item, form_opt), op_values) in parsed.iter().zip(&forms).zip(&arg_vecs) {
                let (ParsedCandidate::Ready { op_name, op, owned }, Some(form)) = (item, form_opt)
                else {
                    if let ParsedCandidate::Immediate(val) = item {
                        results.push(val.clone());
                    }
                    continue;
                };
                let candidate = [Candidate {
                    id: 0,
                    form,
                    arguments: op_values,
                }];
                let mut probe_out = [ProbeEntry {
                    id: 0,
                    affordance: Affordance::Fault,
                }; 1];
                let count = match probe_affordances_with_nonce(
                    &candidate,
                    &snapshot,
                    Some(&policy),
                    nonce,
                    &mut eval,
                    &mut probe_out,
                ) {
                    Ok(n) => n,
                    Err(err) => {
                        results.push(json!({
                            "operation": *op_name,
                            "status": "read_error",
                            "message": err.to_string()
                        }));
                        continue;
                    }
                };
                debug_assert_eq!(count, 1);
                let handoff = materialize_handoff_url(op, owned);
                match probe_out[0].affordance {
                    Affordance::Ready {
                        effect,
                        changes,
                        changed_rows,
                        changed_fields,
                        receipt,
                    } => {
                        let hex = hex_string(receipt);
                        results.push(json!({
                            "operation": *op_name,
                            "status": "ready",
                            "effect": effect_str(effect),
                            "changes": changes,
                            "changed_rows": changed_rows,
                            "changed_fields": changed_fields,
                            "receipt": hex,
                            "handoff_url": handoff,
                        }));
                    }
                    Affordance::Denied(denial) => {
                        let (code, detail) = denial_json(denial, Some(op), self.commit_epoch);
                        denied_audits.push(((*op_name).to_string(), code.to_string()));
                        results.push(json!({
                            "operation": *op_name,
                            "status": "denied",
                            "denial": code,
                            "detail": detail,
                        }));
                    }
                    Affordance::Refused { code } => {
                        results.push(json!({
                            "operation": *op_name,
                            "status": "refused",
                            "code": code,
                            "refusal_code": refusal_name(op, code),
                        }));
                    }
                    Affordance::NotHeld => results.push(json!({
                        "operation": *op_name,
                        "status": "not_held"
                    })),
                    Affordance::InvalidArguments => results.push(json!({
                        "operation": *op_name,
                        "status": "invalid_arguments"
                    })),
                    Affordance::StoredMismatch { slot, field } => results.push(json!({
                        "operation": *op_name,
                        "status": "stored_mismatch",
                        "slot": slot,
                        "field": field,
                    })),
                    Affordance::Fault => results.push(json!({
                        "operation": *op_name,
                        "status": "fault"
                    })),
                }
            }
        }

        for (op_name, code) in denied_audits {
            self.record_audit(&op_name, "probe", &code, false, None, 0, 0, 0, None);
        }

        Ok((json!({ "results": results }), false))
    }

    fn tool_dry_run(&mut self, args: &Map<String, Value>) -> Result<(Value, bool), (i32, String)> {
        reject_unknown_keys(args, &["operation", "args"])?;
        let Some(op_name) = args.get("operation").and_then(Value::as_str) else {
            return Err((-32602, "dry_run requires string `operation`".into()));
        };
        let Some(op_args) = args.get("args").and_then(Value::as_object) else {
            return Err((-32602, "dry_run requires object `args`".into()));
        };
        let Some(op) = self.operations.get(op_name) else {
            return Ok((
                json!({ "ok": false, "error": "unknown_operation", "operation": op_name }),
                true,
            ));
        };
        let owned = match decode_args(op, op_args) {
            Ok(v) => v,
            Err(msg) => {
                return Ok((
                    json!({
                        "ok": false,
                        "error": "invalid_arguments",
                        "operation": op_name,
                        "message": msg
                    }),
                    true,
                ));
            }
        };
        let handoff = materialize_handoff_url(op, &owned);
        let outcome = {
            let snapshot = self.host.snapshot();
            let policy = self.policy.as_policy();
            let nonce = Some(self.commit_epoch);
            let form = op.form.form();
            let op_values: Vec<OpValue<'_>> = owned.iter().map(OwnedArg::as_op).collect();
            let mut eval = Evaluation::new();
            match dry_run_authorized_with_nonce(
                &form, &op_values, &snapshot, &policy, nonce, &mut eval,
            ) {
                Err(err) => Err(err.to_string()),
                Ok(Err(denial)) => Ok(Err(denial)),
                Ok(Ok(dry)) => {
                    let changes: Vec<Value> = eval
                        .changes()
                        .map(|change| {
                            let collection_name = self.collection_names.get(&change.collection);
                            let fields: Vec<Value> = change
                                .diffs(&snapshot)
                                .map(|(field, before, after)| {
                                    let field_name =
                                        self.field_names.get(&(change.collection, field));
                                    let redacted = self.is_redacted(change.collection, field);
                                    let before_json = match before {
                                        None => Value::Null,
                                        Some(_) if redacted => Value::String("[redacted]".into()),
                                        Some(val) => op_value_json(val),
                                    };
                                    let after_json = if redacted {
                                        Value::String("[redacted]".into())
                                    } else {
                                        op_value_json(after)
                                    };
                                    json!({
                                        "field": field,
                                        "field_name": field_name,
                                        "before": before_json,
                                        "after": after_json,
                                        "redacted": redacted,
                                    })
                                })
                                .collect();
                            json!({
                                "collection": change.collection,
                                "collection_name": collection_name,
                                "key": change.key.iter().copied().map(op_value_json).collect::<Vec<_>>(),
                                "fields": fields,
                            })
                        })
                        .collect();
                    let refusal = match dry.verdict {
                        Verdict::Refused(code) => Some(refusal_name(op, code)),
                        _ => None,
                    };
                    let read_count = eval.reads().count();
                    Ok(Ok((dry, refusal, read_count, changes)))
                }
            }
        };

        match outcome {
            Err(msg) => Ok((
                json!({ "ok": false, "error": "read_error", "operation": op_name, "message": msg }),
                true,
            )),
            Ok(Err(denial)) => {
                let op = self.operations.get(op_name);
                let (code, detail) = denial_json(denial, op, self.commit_epoch);
                self.record_audit(op_name, "dry_run", code, false, None, 0, 0, 0, None);
                Ok((
                    json!({
                        "ok": false,
                        "operation": op_name,
                        "denial": code,
                        "detail": detail,
                    }),
                    true,
                ))
            }
            Ok(Ok((dry, refusal, read_count, changes))) => {
                let hex = hex_string(dry.receipt);
                Ok((
                    json!({
                        "ok": matches!(dry.verdict, Verdict::Changed | Verdict::Unchanged),
                        "operation": op_name,
                        "effect": effect_str(dry.effect),
                        "verdict": verdict_str(dry.verdict),
                        "refusal_code": refusal,
                        "read_count": read_count,
                        "changed_rows": dry.changed_rows,
                        "changed_fields": dry.changed_fields,
                        "changes": changes,
                        "receipt": hex,
                        "handoff_url": handoff,
                    }),
                    false,
                ))
            }
        }
    }
}

pub(crate) fn parse_max_bytes(raw: Option<&Value>, tool: &str) -> Result<usize, (i32, String)> {
    match raw {
        None => Ok(DEFAULT_PAGE_BYTES),
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                (
                    -32602,
                    format!("{tool} `max_bytes` must be a non-negative integer"),
                )
            })?;
            Ok(usize::try_from(n)
                .unwrap_or(MAX_PAGE_BYTES)
                .clamp(MIN_PAGE_BYTES, MAX_PAGE_BYTES))
        }
    }
}

fn describe_operation(op: &RegisteredOperation) -> Value {
    let form = op.form.form();
    let fp = form.footprint();
    let mut properties = Map::new();
    for (name, ty) in op.param_names.iter().zip(form.params()) {
        properties.insert(name.clone(), json!({ "type": type_str(ty) }));
    }
    json!({
        "name": op.name,
        "description": op.description,
        "effect": effect_str(fp.effect),
        "read_collections": fp.read_collections(),
        "write_collections": fp.write_collections(),
        "refusal_codes": op.refusal_codes,
        "handoff_route": op.handoff_route,
        "input_schema": {
            "type": "object",
            "properties": Value::Object(properties),
            "required": op.param_names,
            "additionalProperties": false,
        }
    })
}

pub(crate) fn type_str(ty: Type) -> &'static str {
    match ty {
        Type::Text => "string",
        Type::Int => "integer",
        Type::Bool => "boolean",
    }
}

fn paginate_items(scope: &str, items: &[Value], offset: usize, max_bytes: usize) -> (Value, bool) {
    let total = items.len();
    let start = offset.min(total);
    let mut page: Vec<Value> = Vec::new();
    for item in &items[start..] {
        page.push(item.clone());
        let next_offset = (start + page.len() < total).then_some(start + page.len());
        let candidate = json!({
            "scope": scope,
            "total": total,
            "offset": start,
            "returned": page.len(),
            "next_offset": next_offset,
            "truncated": next_offset.is_some(),
            "items": page,
        });
        let encoded_len = serde_json::to_string(&candidate).map_or(usize::MAX, |s| s.len());
        if encoded_len > max_bytes {
            if page.len() == 1 {
                return (
                    json!({
                        "ok": false,
                        "error": "item_too_large",
                        "scope": scope,
                        "offset": start,
                        "max_bytes": max_bytes,
                    }),
                    true,
                );
            }
            page.pop();
            break;
        }
    }
    let returned = page.len();
    let next_offset = (start + returned < total).then_some(start + returned);
    (
        json!({
            "scope": scope,
            "total": total,
            "offset": start,
            "returned": returned,
            "next_offset": next_offset,
            "truncated": next_offset.is_some(),
            "items": page,
        }),
        false,
    )
}

pub(crate) fn decode_args(
    op: &RegisteredOperation,
    args: &Map<String, Value>,
) -> Result<Vec<OwnedArg>, String> {
    for key in args.keys() {
        if !op.param_names.iter().any(|p| p == key) {
            return Err(format!("unexpected parameter `{key}`"));
        }
    }
    let mut out = Vec::with_capacity(op.param_names.len());
    for (name, ty) in op.param_names.iter().zip(op.form.form().params()) {
        let Some(value) = args.get(name) else {
            return Err(format!("missing required parameter `{name}`"));
        };
        out.push(decode_scalar(name, ty, value)?);
    }
    Ok(out)
}

pub(crate) fn decode_scalar(name: &str, ty: Type, value: &Value) -> Result<OwnedArg, String> {
    match ty {
        Type::Text => value
            .as_str()
            .map(|s| OwnedArg::Text(s.to_string()))
            .ok_or_else(|| format!("parameter `{name}` must be a string")),
        Type::Int => value
            .as_i64()
            .map(OwnedArg::Int)
            .ok_or_else(|| format!("parameter `{name}` must be a 64-bit integer")),
        Type::Bool => value
            .as_bool()
            .map(OwnedArg::Bool)
            .ok_or_else(|| format!("parameter `{name}` must be a boolean")),
    }
}

pub(crate) fn materialize_handoff_url(
    op: &RegisteredOperation,
    args: &[OwnedArg],
) -> Option<String> {
    let template = op.handoff_route.as_deref()?;
    let mut out = String::with_capacity(template.len() + 16);
    for (idx, seg) in template.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        if let Some(param_name) = seg.strip_prefix(':') {
            let pos = op.param_names.iter().position(|p| p == param_name)?;
            let raw = args.get(pos)?.as_route_segment();
            if raw.is_empty()
                || raw == "."
                || raw == ".."
                || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return None;
            }
            percent_encode_segment(&raw, &mut out);
        } else {
            out.push_str(seg);
        }
    }
    Some(out)
}

fn percent_encode_segment(raw: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
}

pub(crate) fn reject_unknown_keys(
    map: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), (i32, String)> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err((-32602, format!("unknown argument `{key}`")));
        }
    }
    Ok(())
}

pub(crate) fn effect_str(effect: EffectClass) -> &'static str {
    match effect {
        EffectClass::ReadOnly => "read_only",
        EffectClass::Mutating => "mutating",
    }
}

pub(crate) fn verdict_str(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Changed => "changed",
        Verdict::Unchanged => "unchanged",
        Verdict::Refused(_) => "refused",
        Verdict::NotHeld => "not_held",
        Verdict::Arguments => "arguments",
        Verdict::Stored { .. } => "stored",
        Verdict::Fault => "fault",
    }
}

pub(crate) fn refusal_name(op: &RegisteredOperation, code: u8) -> String {
    op.refusal_codes
        .get(usize::from(code))
        .cloned()
        .unwrap_or_else(|| format!("CODE_{code}"))
}

pub(crate) fn op_value_json(v: OpValue<'_>) -> Value {
    match v {
        OpValue::Text(s) => Value::String(s.to_string()),
        OpValue::Int(n) => json!(n),
        OpValue::Bool(b) => Value::Bool(b),
    }
}

pub(crate) fn owned_value_json(v: &OwnedValue) -> Value {
    match v {
        OwnedValue::Text(s) => Value::String(s.clone()),
        OwnedValue::Int(n) => json!(*n),
        OwnedValue::Bool(b) => Value::Bool(*b),
    }
}

pub(crate) fn to_owned_value(v: OpValue<'_>) -> OwnedValue {
    match v {
        OpValue::Text(s) => OwnedValue::Text(s.to_string()),
        OpValue::Int(n) => OwnedValue::Int(n),
        OpValue::Bool(b) => OwnedValue::Bool(b),
    }
}

pub(crate) fn hex_string(receipt: CommitReceipt) -> String {
    let bytes = receipt.to_hex();
    core::str::from_utf8(&bytes)
        .expect("hex is ASCII")
        .to_string()
}

pub(crate) fn drift_detail(
    actual_verdict: Verdict,
    actual_changed_rows: usize,
    actual_changed_fields: usize,
    op: Option<&RegisteredOperation>,
    commit_epoch: u64,
) -> Value {
    let actual_refusal_code = match (actual_verdict, op) {
        (Verdict::Refused(code), Some(registered)) => Some(refusal_name(registered, code)),
        (Verdict::Refused(code), None) => Some(format!("CODE_{code}")),
        _ => None,
    };
    let next_action = match actual_verdict {
        Verdict::Refused(_) | Verdict::Arguments => "adjust_args",
        _ => "re_run_dry_run",
    };
    json!({
        "actual_verdict": verdict_str(actual_verdict),
        "actual_refusal_code": actual_refusal_code,
        "actual_changed_rows": actual_changed_rows,
        "actual_changed_fields": actual_changed_fields,
        "commit_epoch": commit_epoch,
        "next_action": next_action,
    })
}

pub(crate) fn denial_json(
    denial: DelegationDenial,
    op: Option<&RegisteredOperation>,
    commit_epoch: u64,
) -> (&'static str, Value) {
    match denial {
        DelegationDenial::WriteNotPermitted => ("write_not_permitted", json!({})),
        DelegationDenial::ReceiptRequired => ("receipt_required", json!({})),
        DelegationDenial::ReceiptDrifted {
            actual_verdict,
            actual_changed_rows,
            actual_changed_fields,
        } => (
            "receipt_drifted",
            drift_detail(
                actual_verdict,
                actual_changed_rows,
                actual_changed_fields,
                op,
                commit_epoch,
            ),
        ),
        DelegationDenial::CollectionNotAllowed { collection } => (
            "collection_not_allowed",
            json!({ "collection": collection }),
        ),
        DelegationDenial::RowBudgetExceeded {
            changed_rows,
            limit,
        } => (
            "row_budget_exceeded",
            json!({ "changed_rows": changed_rows, "limit": limit }),
        ),
        DelegationDenial::FieldBudgetExceeded {
            changed_fields,
            limit,
        } => (
            "field_budget_exceeded",
            json!({ "changed_fields": changed_fields, "limit": limit }),
        ),
    }
}
