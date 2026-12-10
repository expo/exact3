//! Contract vNext driver passes (`LLP 1218.000`, `LLP 1223.002`):
//! - Canonical compile-time `assert` evaluator lowered through `contract_lower`
//!   and executed on `exact-core-eval` + `exact-stdlib` (emits 0 bytes into the `Plan`).
//! - Structured `previews_json` export for source-resident `preview "..." (...)` blocks.
//! - Structured `why_json` provenance query tracing upstream dependencies and downstream
//!   readers of any declared state, derive/query, resource, prop, style, shape, or fn.

use crate::CompileError;
use contract_syntax::{Component, Expr, File, Node, Span, Stmt};
use contract_types::Types;
use exact_core_eval::{Scope as EvalScope, Step, Trap};
use exact_plan::{Code, Plan, SlotsId, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

/// Pure deterministic `exact-core-eval` scope for compile-time `assert` and
/// static `pages=` evaluation (`LLP 1223.002` D1, `LLP 1234` D4, `LLP 1235` D1):
/// traps all state, resource, clock, and host hooks while permitting `#locale` /
/// `#format` constant slots and constant `@data_*` derives.
pub(crate) struct PureAssertScope<'a> {
    pub(crate) plan: &'a Plan,
    pub(crate) derive_cache: BTreeMap<u32, Value>,
}

impl<'a> PureAssertScope<'a> {
    pub(crate) fn new(plan: &'a Plan) -> Self {
        Self {
            plan,
            derive_cache: BTreeMap::new(),
        }
    }
}

impl EvalScope for PureAssertScope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        let Some(row) = self.plan.slots.get(slot.0 as usize) else {
            return Err(Trap::Malformed { pc });
        };
        let name = self.plan.str(row.name);
        if name == "#locale" || name == "#format" {
            let steps = exact_core_eval::lower(self.plan.code(row.init))
                .map_err(|_| Trap::Malformed { pc })?;
            let mut inner = PureAssertScope::new(self.plan);
            return exact_core_eval::run(&steps, self.plan, &mut inner);
        }
        Err(Trap::Malformed { pc })
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        if let Some(cached) = self.derive_cache.get(&index) {
            return Ok(cached.clone());
        }
        let Some(row) = self.plan.derives.get(index as usize) else {
            return Err(Trap::Malformed { pc });
        };
        if !self.plan.str(row.name).starts_with("@data_") {
            return Err(Trap::Malformed { pc });
        }
        let steps =
            exact_core_eval::lower(self.plan.code(row.body)).map_err(|_| Trap::Malformed { pc })?;
        let val = exact_core_eval::run(&steps, self.plan, self)?;
        self.derive_cache.insert(index, val.clone());
        Ok(val)
    }

    fn executable(&self, _id: u32) -> Option<Rc<[Step]>> {
        None
    }

    fn cut(&self, _region: Option<u32>) -> Option<u16> {
        None
    }
}

/// Format an `exact_plan::Value` using canonical `exact_num::js` formatting for numbers.
pub(crate) fn format_value(value: &Value) -> String {
    match value {
        Value::Number(n) => exact_num::js(*n),
        Value::Bool(b) => b.to_string(),
        Value::InlineStr(_) | Value::HeapStr(_) => {
            format!("{:?}", value.as_str().unwrap_or_default())
        }
        Value::Unit => "()".to_string(),
        Value::Option(None) => "none".to_string(),
        Value::Option(Some(inner)) => format!("some({})", format_value(inner)),
        Value::List(items) => {
            let parts: Vec<String> = items.iter().map(format_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Record(fields) => {
            let parts: Vec<String> = fields.iter().map(format_value).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn eval_code(plan: &Plan, code: Code, span: Span) -> Result<Value, CompileError> {
    let steps = exact_core_eval::lower(plan.code(code)).map_err(|err| {
        assert_err(
            "assert-eval",
            format!("failed to decode compile-time assertion bytecode: {err}"),
            span,
        )
    })?;
    let mut scope = PureAssertScope::new(plan);
    exact_core_eval::run(&steps, plan, &mut scope).map_err(|trap| {
        let id = match trap {
            Trap::IterationLimit { .. }
            | Trap::CallLimit { .. }
            | Trap::CallDepth { .. }
            | Trap::ValueTooLarge { .. }
            | Trap::ValueTooDeep { .. } => "assert-budget",
            _ => "assert-eval",
        };
        assert_err(
            id,
            format!("compile-time assertion trapped during evaluation: {trap:?}"),
            span,
        )
    })
}

pub(crate) fn assert_err(id: &str, message: impl Into<String>, span: Span) -> CompileError {
    CompileError {
        pass: "assert",
        id: id.into(),
        message: message.into(),
        span,
        file: None,
        related: Box::new([]),
    }
}

/// Evaluate all top-level pure `assert` declarations in `checked` at compile time
/// using canonical `contract_lower` bytecode and `exact-core-eval` (`LLP 1223.002` D1).
/// Emits 0 bytes into the shipped `Plan`; fails loudly with `assert-failed` on mismatch.
pub(crate) fn eval_asserts(checked: &contract_types::Checked<'_>) -> Result<(), Vec<CompileError>> {
    let Some((plan, items)) = contract_lower::compile_assert_plan(checked)
        .map_err(|errs| errs.into_iter().map(CompileError::from).collect::<Vec<_>>())?
    else {
        return Ok(());
    };

    let mut errors = Vec::new();
    for item in items {
        let lhs_val = match eval_code(&plan, item.lhs, item.span) {
            Ok(v) => v,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        if let Some(rhs_code) = item.rhs {
            let rhs_val = match eval_code(&plan, rhs_code, item.span) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            };
            match exact_core_eval::equal(&lhs_val, &rhs_val) {
                Some(true) => {}
                Some(false) => {
                    let both_nan = matches!(
                        (&lhs_val, &rhs_val),
                        (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan()
                    );
                    let note = if both_nan {
                        "; note: under IEEE-754, NaN === NaN is always false; use `assert (x) != (x)` to check for NaN"
                    } else {
                        ""
                    };
                    errors.push(assert_err(
                        "assert-failed",
                        format!(
                            "compile-time assertion failed: expected `{}`, got `{}`{note}",
                            format_value(&rhs_val),
                            format_value(&lhs_val)
                        ),
                        item.span,
                    ));
                }
                None => {
                    errors.push(assert_err(
                        "assert-failed",
                        format!(
                            "compile-time assertion failed: incomparable values `{}` and `{}`",
                            format_value(&lhs_val),
                            format_value(&rhs_val)
                        ),
                        item.span,
                    ));
                }
            }
        } else if lhs_val != Value::Bool(true) {
            errors.push(assert_err(
                "assert-failed",
                format!(
                    "compile-time assertion evaluated to `{}` (expected `true`)",
                    format_value(&lhs_val)
                ),
                item.span,
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Export all source-resident `preview "..." (...)` blocks in `file` as structured JSON.
pub fn previews_json(file: &File) -> serde_json::Value {
    let items: Vec<serde_json::Value> = file
        .previews()
        .iter()
        .map(|p| {
            let mut opts = serde_json::Map::new();
            for o in &p.options {
                let v = match &o.value {
                    Expr::Str(s, _) => serde_json::Value::String(s.clone()),
                    Expr::Number(n, _) => serde_json::json!(n),
                    Expr::Bool(b, _) => serde_json::Value::Bool(*b),
                    other => serde_json::Value::String(format!("{other:?}")),
                };
                opts.insert(o.name.clone(), v);
            }
            let components: Vec<String> = Node::walk(&p.body)
                .filter_map(|n| match n {
                    Node::Use { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            serde_json::json!({
                "name": p.name,
                "line": p.span.line,
                "options": opts,
                "components": components,
            })
        })
        .collect();
    serde_json::json!({ "previews": items })
}

/// Answer *"why does `<query>` have its value/type?"* with structured dependency provenance
/// over a single already-parsed [`File`].
pub fn why_json(file: &File, query: &str) -> serde_json::Value {
    let checked = contract_types::check_all(file, false, contract_lower::tags::style, None).ok();
    let matches = collect_why_matches(file, checked.as_ref().map(|c| &c.types), None, query);
    serde_json::json!({
        "query": query,
        "matches": matches,
    })
}

/// Multi-file provenance query over the full `use` graph (`LLP 1223.003` D3).
///
/// Resolves cross-file definitions with exact `{ file, line, col, end_col }` provenance,
/// inferred types, `Action` write footprints, `provide`/`inject` edges, and downstream
/// blast radius. During broken refactors, falls back to per-file partial parsing and
/// returns partial `matches` alongside structured `errors`.
pub fn why_path_json(path: &Path, query: &str, stdin_src: Option<&str>) -> serde_json::Value {
    let src = match stdin_src {
        Some(s) => s.to_string(),
        None => match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                return serde_json::json!({
                    "query": query,
                    "partial": true,
                    "matches": [],
                    "errors": [format!("{}: {e}", path.display())],
                });
            }
        },
    };
    let app_root = match crate::app_root(path) {
        Ok(r) => r,
        Err(errs) => {
            return serde_json::json!({
                "query": query,
                "partial": true,
                "matches": [],
                "errors": errs.iter().map(ToString::to_string).collect::<Vec<_>>(),
            });
        }
    };
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let overlays: Vec<(std::path::PathBuf, String)> = if stdin_src.is_some() {
        if canonical == path {
            vec![(path.to_path_buf(), src.clone())]
        } else {
            vec![
                (canonical.clone(), src.clone()),
                (path.to_path_buf(), src.clone()),
            ]
        }
    } else {
        Vec::new()
    };

    let run = || {
        let mut refused = crate::sources::Refused::default();
        match crate::sources::load_partial(path, &src, &app_root, &mut refused) {
            Ok((mut file, srcs)) => {
                let _ = contract_syntax::normalize_merged(&mut file);
                let mut errors: Vec<serde_json::Value> = refused
                    .errors
                    .iter()
                    .map(|e| {
                        serde_json::from_str(&e.to_json())
                            .unwrap_or_else(|_| serde_json::json!({ "message": e.to_string() }))
                    })
                    .collect();
                let checked = match contract_types::check_all(
                    &file,
                    false,
                    contract_lower::tags::style,
                    None,
                ) {
                    Ok(c) => Some(c),
                    Err(te) => {
                        for err in te {
                            let ce = srcs.resolve(CompileError::from(err));
                            errors.push(serde_json::from_str(&ce.to_json()).unwrap_or_else(
                                |_| serde_json::json!({ "message": ce.to_string() }),
                            ));
                        }
                        None
                    }
                };
                let prov = ProvenanceCtx {
                    sources: &srcs,
                    app_root: &app_root,
                };
                let matches = collect_why_matches(
                    &file,
                    checked.as_ref().map(|c| &c.types),
                    Some(&prov),
                    query,
                );
                let partial = !errors.is_empty();
                let mut out = serde_json::json!({
                    "query": query,
                    "matches": matches,
                });
                if partial {
                    out["partial"] = serde_json::Value::Bool(true);
                    out["errors"] = serde_json::Value::Array(errors);
                }
                out
            }
            Err(load_errs) => {
                let errors: Vec<serde_json::Value> = load_errs
                    .iter()
                    .map(|e| {
                        serde_json::from_str(&e.to_json())
                            .unwrap_or_else(|_| serde_json::json!({ "message": e.to_string() }))
                    })
                    .collect();
                let srcs = crate::sources::read_all(path, &src, &app_root);
                let prov = ProvenanceCtx {
                    sources: &srcs,
                    app_root: &app_root,
                };
                let mut matches = Vec::new();
                for (unit_idx, text) in srcs.texts.iter().enumerate() {
                    let parsed = match contract_syntax::parse_source_partial(text, unit_idx as u32)
                    {
                        Ok(f) => Some(f),
                        Err(p) => p.file.map(|b| *b),
                    };
                    if let Some(mut f) = parsed {
                        let _ = contract_syntax::normalize_merged(&mut f);
                        matches.extend(collect_why_matches(&f, None, Some(&prov), query));
                    }
                }
                serde_json::json!({
                    "query": query,
                    "partial": true,
                    "matches": matches,
                    "errors": errors,
                })
            }
        }
    };

    if overlays.is_empty() {
        run()
    } else {
        crate::sources::with_contract_texts(overlays, run)
    }
}

struct ProvenanceCtx<'a> {
    sources: &'a crate::sources::Sources,
    app_root: &'a Path,
}

impl ProvenanceCtx<'_> {
    fn file_for(&self, span: Span) -> Option<String> {
        let p = self.sources.paths().get(span.source_id as usize)?;
        if let Ok(rel) = p.strip_prefix(self.app_root) {
            Some(rel.to_string_lossy().to_string())
        } else {
            Some(p.to_string_lossy().to_string())
        }
    }
}

fn attach_span(obj: &mut serde_json::Value, span: Span, prov: Option<&ProvenanceCtx<'_>>) {
    if let Some(file) = prov.and_then(|p| p.file_for(span)) {
        obj["file"] = serde_json::Value::String(file);
    }
    obj["line"] = serde_json::json!(span.line);
    obj["col"] = serde_json::json!(span.col);
    obj["end_col"] = serde_json::json!(span.end_col);
}

fn collect_why_matches(
    file: &File,
    types: Option<&Types>,
    prov: Option<&ProvenanceCtx<'_>>,
    query: &str,
) -> Vec<serde_json::Value> {
    let mut matches = Vec::new();

    // Precompute cross-file `provide` / `inject` maps.
    let mut providers_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut injectors_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &file.components {
        for p in &c.provides {
            providers_of
                .entry(p.name.clone())
                .or_default()
                .push(c.name.clone());
        }
        for inj in &c.injects {
            injectors_of
                .entry(inj.name.clone())
                .or_default()
                .push(c.name.clone());
        }
    }

    // Top-level `fn`.
    for f in &file.fns {
        if f.name == query {
            let reads = collect_ident_refs(&f.body);
            let called_by = find_symbol_callers(file, &f.name);
            let params: Vec<_> = f
                .params
                .iter()
                .map(|p| {
                    serde_json::json!({
                        "name": p.name,
                        "type": p.ty.as_ref().map(ToString::to_string),
                    })
                })
                .collect();
            let mut item = serde_json::json!({
                "kind": "fn",
                "name": f.name,
                "params": params,
                "returnType": f.ret.to_string(),
                "reads": reads,
                "calledBy": called_by,
            });
            attach_span(&mut item, f.span, prov);
            matches.push(item);
        }
    }

    // Top-level `shape`.
    for s in &file.shapes {
        if s.name == query {
            let fields: Vec<_> = s
                .fields
                .iter()
                .map(|f| serde_json::json!({ "name": f.name, "type": f.ty.to_string() }))
                .collect();
            let mut item = serde_json::json!({
                "kind": "shape",
                "name": s.name,
                "fields": fields,
                "usedBy": find_type_users(file, &s.name),
            });
            attach_span(&mut item, s.span, prov);
            matches.push(item);
        }
    }

    // Top-level tagged `enum` and string-vocab `enum`.
    for e in &file.enums {
        if e.name == query {
            let variants: Vec<_> = e
                .variants
                .iter()
                .map(|v| {
                    serde_json::json!({
                        "name": v.name,
                        "fields": v.fields.iter().map(|f| serde_json::json!({
                            "name": f.name,
                            "type": f.ty.to_string(),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let mut item = serde_json::json!({
                "kind": "enum",
                "name": e.name,
                "variants": variants,
                "usedBy": find_type_users(file, &e.name),
            });
            attach_span(&mut item, e.span, prov);
            matches.push(item);
        }
    }
    if let Some(vn) = file.vnext() {
        for (ename, vocab) in &vn.enum_vocabs {
            if ename == query {
                let mut item = serde_json::json!({
                    "kind": "enum",
                    "name": ename,
                    "values": vocab.values,
                    "default": vocab.default,
                    "usedBy": find_type_users(file, ename),
                });
                attach_span(&mut item, vocab.span, prov);
                matches.push(item);
            }
        }
    }

    // Top-level `style`.
    for st in &file.styles {
        if st.name == query {
            let used_by = find_style_users(file, &st.name);
            let mut item = serde_json::json!({
                "kind": "style",
                "name": st.name,
                "base": st.base,
                "params": st.params.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
                "usedBy": used_by,
            });
            attach_span(&mut item, st.span, prov);
            matches.push(item);
        }
    }

    // Top-level build-time static `data` (`LLP 1234`).
    for d in file.data_decls() {
        if d.name == query {
            let mut item = serde_json::json!({
                "kind": "data",
                "name": d.name,
                "type": d.ty.to_string(),
                "path": d.path,
                "readBy": find_symbol_callers(file, &d.name),
            });
            attach_span(&mut item, d.span, prov);
            matches.push(item);
        }
    }

    // Top-level `source` / `api` endpoints.
    let api_aliases = file.vnext().map(|v| &v.api_aliases);
    let mut matched_sources = BTreeSet::new();
    if let Some(aliases) = api_aliases {
        // Match `apiName` (group) or `apiName.endpoint`.
        let group_endpoints: Vec<_> = aliases
            .iter()
            .filter(|((api, ep), _)| api == query || format!("{api}.{ep}") == query)
            .collect();
        for ((api, ep), lowered_src) in group_endpoints {
            if let Some(src) = file.sources.iter().find(|s| &s.name == lowered_src) {
                matched_sources.insert(src.name.clone());
                let mut item = serde_json::json!({
                    "kind": "api",
                    "api": api,
                    "endpoint": ep,
                    "name": format!("{api}.{ep}"),
                    "loweredSource": src.name,
                    "shape": src.shape.to_string(),
                    "usedBy": find_source_users(file, &src.name),
                });
                attach_span(&mut item, src.span, prov);
                matches.push(item);
            }
        }
    }
    for src in &file.sources {
        if src.name == query && !matched_sources.contains(&src.name) {
            let mut item = serde_json::json!({
                "kind": "source",
                "name": src.name,
                "shape": src.shape.to_string(),
                "usedBy": find_source_users(file, &src.name),
            });
            attach_span(&mut item, src.span, prov);
            matches.push(item);
        }
    }

    // Top-level `routes` and individual route entries.
    if let Some(router) = &file.routes {
        if router.slot == query {
            let route_names: Vec<String> = router.rows.iter().map(|r| r.name.clone()).collect();
            let mut item = serde_json::json!({
                "kind": "routes",
                "name": router.slot,
                "routes": route_names,
            });
            attach_span(&mut item, router.span, prov);
            matches.push(item);
        }
        for r in &router.rows {
            if r.name == query || format!("{}.{}", router.slot, r.name) == query {
                let mut item = serde_json::json!({
                    "kind": "route",
                    "router": router.slot,
                    "name": r.name,
                    "path": r.pattern,
                    "component": r.component,
                });
                attach_span(&mut item, r.span, prov);
                matches.push(item);
            }
        }
    }

    // Components and their members (`prop`, `inject`, `provide`, `state`, `derive`/`query`, `resource`, `mutation`, `action`).
    for (ci, c) in file.components.iter().enumerate() {
        let ct = types.and_then(|t| t.components.get(ci));

        if c.name == query {
            let rendered_by = find_component_callers(file, &c.name);
            let mut item = serde_json::json!({
                "kind": "component",
                "name": c.name,
                "props": c.props.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
                "injects": c.injects.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
                "provides": c.provides.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
                "states": c.states.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
                "derives": c.derives.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
                "resources": c.resources.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
                "mutations": c.mutations.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
                "actions": c.actions.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
                "renderedBy": rendered_by,
            });
            attach_span(&mut item, c.span, prov);
            matches.push(item);
        }

        for (pi, p) in c.props.iter().enumerate() {
            if p.name == query || format!("{}.{}", c.name, p.name) == query {
                let ty_str = ct
                    .and_then(|t| t.props.get(pi))
                    .map(ToString::to_string)
                    .or_else(|| p.ty.as_ref().map(ToString::to_string));
                let mut item = serde_json::json!({
                    "kind": "prop",
                    "component": c.name,
                    "name": p.name,
                    "type": ty_str,
                    "hasDefault": file.prop_default(&c.name, &p.name).is_some(),
                    "readBy": component_readers(c, &p.name),
                    "blastRadius": component_blast_radius(c, &p.name, &injectors_of),
                });
                attach_span(&mut item, p.span, prov);
                matches.push(item);
            }
        }
        for (ii, inj) in c.injects.iter().enumerate() {
            if inj.name == query || format!("{}.{}", c.name, inj.name) == query {
                let ty_str = ct
                    .and_then(|t| t.props.get(c.props.len() + ii))
                    .map(ToString::to_string)
                    .or_else(|| inj.ty.as_ref().map(ToString::to_string));
                let mut item = serde_json::json!({
                    "kind": "inject",
                    "component": c.name,
                    "name": inj.name,
                    "type": ty_str,
                    "providedBy": providers_of.get(&inj.name).cloned().unwrap_or_default(),
                    "readBy": component_readers(c, &inj.name),
                    "blastRadius": component_blast_radius(c, &inj.name, &injectors_of),
                });
                attach_span(&mut item, inj.span, prov);
                matches.push(item);
            }
        }
        for b in &c.provides {
            if b.name == query || format!("{}.{}", c.name, b.name) == query {
                let mut item = serde_json::json!({
                    "kind": "provide",
                    "component": c.name,
                    "name": b.name,
                    "reads": collect_ident_refs(&b.expr),
                    "injectedBy": injectors_of.get(&b.name).cloned().unwrap_or_default(),
                });
                attach_span(&mut item, b.span, prov);
                matches.push(item);
            }
        }
        for (si, st) in c.states.iter().enumerate() {
            if st.name == query || format!("{}.{}", c.name, st.name) == query {
                let writers: Vec<String> = c
                    .actions
                    .iter()
                    .filter(|a| stmts_assign(&a.body, &st.name))
                    .map(|a| a.name.clone())
                    .collect();
                let ty_str = ct.and_then(|t| t.slots.get(si)).map(ToString::to_string);
                let mut item = serde_json::json!({
                    "kind": "state",
                    "component": c.name,
                    "name": st.name,
                    "type": ty_str,
                    "reads": collect_ident_refs(&st.expr),
                    "writtenBy": writers,
                    "readBy": component_readers(c, &st.name),
                    "blastRadius": component_blast_radius(c, &st.name, &injectors_of),
                });
                attach_span(&mut item, st.span, prov);
                matches.push(item);
            }
        }
        for (di, d) in c.derives.iter().enumerate() {
            if d.name == query || format!("{}.{}", c.name, d.name) == query {
                let reads = collect_ident_refs(&d.expr);
                let ty_str = ct.and_then(|t| t.derives.get(di)).map(ToString::to_string);
                let mut item = serde_json::json!({
                    "kind": "derive",
                    "component": c.name,
                    "name": d.name,
                    "type": ty_str,
                    "reads": reads,
                    "readBy": component_readers(c, &d.name),
                    "blastRadius": component_blast_radius(c, &d.name, &injectors_of),
                });
                attach_span(&mut item, d.span, prov);
                matches.push(item);
            }
        }
        for (ri, r) in c.resources.iter().enumerate() {
            if r.name == query || format!("{}.{}", c.name, r.name) == query {
                let mut reads = BTreeSet::new();
                for a in &r.args {
                    reads.extend(collect_ident_refs(a));
                }
                if let Some(g) = &r.gate {
                    reads.extend(collect_ident_refs(g));
                }
                let ty_str = ct
                    .and_then(|t| t.resources.get(ri))
                    .map(ToString::to_string)
                    .unwrap_or_else(|| r.shape.to_string());
                let mut item = serde_json::json!({
                    "kind": "resource",
                    "component": c.name,
                    "name": r.name,
                    "type": ty_str,
                    "source": r.source,
                    "shape": r.shape.to_string(),
                    "reads": reads.into_iter().collect::<Vec<_>>(),
                    "readBy": component_readers(c, &r.name),
                    "blastRadius": component_blast_radius(c, &r.name, &injectors_of),
                });
                attach_span(&mut item, r.span, prov);
                matches.push(item);
            }
        }
        for (mi, m) in c.mutations.iter().enumerate() {
            if m.name == query || format!("{}.{}", c.name, m.name) == query {
                let ty_str = ct
                    .and_then(|t| t.mutations.get(mi))
                    .map(ToString::to_string)
                    .unwrap_or_else(|| m.shape.to_string());
                let refreshes: Vec<&str> = m.refreshes.iter().map(|(n, _)| n.as_str()).collect();
                let mut item = serde_json::json!({
                    "kind": "mutation",
                    "component": c.name,
                    "name": m.name,
                    "type": ty_str,
                    "shape": m.shape.to_string(),
                    "refreshes": refreshes,
                    "then": m.then.as_ref().map(|(n, _)| n.clone()),
                    "readBy": component_readers(c, &m.name),
                });
                attach_span(&mut item, m.span, prov);
                matches.push(item);
            }
        }
        for (ai, a) in c.actions.iter().enumerate() {
            if a.name == query || format!("{}.{}", c.name, a.name) == query {
                let mut writes = BTreeSet::new();
                for eff in a.effects() {
                    writes.insert(eff.target.to_string());
                }
                let mut reads = BTreeSet::new();
                let mut refreshes = BTreeSet::new();
                collect_action_footprint(
                    c,
                    &a.body,
                    &mut writes,
                    &mut reads,
                    &mut refreshes,
                    &mut BTreeSet::new(),
                );
                let params: Vec<_> = a
                    .params
                    .iter()
                    .enumerate()
                    .map(|(pi, p)| {
                        let pty = ct
                            .and_then(|t| t.actions.get(ai))
                            .and_then(|ps| ps.get(pi))
                            .map(ToString::to_string)
                            .or_else(|| p.ty.as_ref().map(ToString::to_string));
                        serde_json::json!({ "name": p.name, "type": pty })
                    })
                    .collect();
                let mut item = serde_json::json!({
                    "kind": "action",
                    "component": c.name,
                    "name": a.name,
                    "params": params,
                    "writes": writes.into_iter().collect::<Vec<_>>(),
                    "refreshes": refreshes.into_iter().collect::<Vec<_>>(),
                    "reads": reads.into_iter().collect::<Vec<_>>(),
                    "invokedBy": component_readers(c, &a.name),
                    "injectedBy": c.provides.iter()
                        .filter(|b| collect_ident_refs(&b.expr).iter().any(|id| id == &a.name))
                        .flat_map(|b| injectors_of.get(&b.name).cloned().unwrap_or_default())
                        .collect::<Vec<_>>(),
                });
                attach_span(&mut item, a.span, prov);
                matches.push(item);
            }
        }
    }

    matches
}

fn find_symbol_callers(file: &File, target: &str) -> Vec<String> {
    let mut callers = BTreeSet::new();
    for f in &file.fns {
        if f.name != target && collect_ident_refs(&f.body).iter().any(|n| n == target) {
            callers.insert(format!("fn:{}", f.name));
        }
    }
    if let Some(router) = &file.routes {
        for r in &router.rows {
            if let Some(pages) = r.fields.iter().find(|f| f.name == "pages") {
                if collect_ident_refs(&pages.value).iter().any(|n| n == target) {
                    callers.insert(format!("route:{}.{}.pages", router.slot, r.name));
                }
            }
        }
    }
    for c in &file.components {
        for r in component_readers(c, target) {
            callers.insert(format!("{}.{r}", c.name));
        }
    }
    callers.into_iter().collect()
}

fn find_component_callers(file: &File, target: &str) -> Vec<String> {
    let mut callers = BTreeSet::new();
    for c in &file.components {
        if Node::walk(&c.view).any(|n| matches!(n, Node::Use { name, .. } if name == target)) {
            callers.insert(format!("component:{}", c.name));
        }
    }
    if let Some(router) = &file.routes {
        for r in &router.rows {
            if r.component.as_deref() == Some(target) {
                callers.insert(format!("route:{}.{}", router.slot, r.name));
            }
        }
    }
    callers.into_iter().collect()
}

fn find_type_users(file: &File, target: &str) -> Vec<String> {
    fn uses_ty(ty: &contract_syntax::TypeExpr, target: &str) -> bool {
        match ty {
            contract_syntax::TypeExpr::Named(n, _) => n == target,
            contract_syntax::TypeExpr::Option(i, _)
            | contract_syntax::TypeExpr::List(i, _)
            | contract_syntax::TypeExpr::BoundedList(i, _, _) => uses_ty(i, target),
            contract_syntax::TypeExpr::Action(Some(ps), _) => ps.iter().any(|p| uses_ty(p, target)),
            _ => false,
        }
    }
    let mut users = BTreeSet::new();
    for s in &file.shapes {
        if s.name != target && s.fields.iter().any(|f| uses_ty(&f.ty, target)) {
            users.insert(format!("shape:{}", s.name));
        }
    }
    for f in &file.fns {
        if uses_ty(&f.ret, target)
            || f.params
                .iter()
                .any(|p| p.ty.as_ref().is_some_and(|t| uses_ty(t, target)))
            || collect_ident_refs(&f.body).iter().any(|n| n == target)
        {
            users.insert(format!("fn:{}", f.name));
        }
    }
    for d in file.data_decls() {
        if uses_ty(&d.ty, target) {
            users.insert(format!("data:{}", d.name));
        }
    }
    for src in &file.sources {
        if uses_ty(&src.shape, target)
            || src
                .params
                .iter()
                .any(|p| p.ty.as_ref().is_some_and(|t| uses_ty(t, target)))
        {
            users.insert(format!("source:{}", src.name));
        }
    }
    for c in &file.components {
        let hit = c
            .props
            .iter()
            .chain(&c.injects)
            .any(|p| p.ty.as_ref().is_some_and(|t| uses_ty(t, target)))
            || c.resources.iter().any(|r| uses_ty(&r.shape, target))
            || c.mutations.iter().any(|m| uses_ty(&m.shape, target))
            || !component_readers(c, target).is_empty();
        if hit {
            users.insert(format!("component:{}", c.name));
        }
    }
    users.into_iter().collect()
}

fn find_style_users(file: &File, target: &str) -> Vec<String> {
    let mut users = BTreeSet::new();
    for st in &file.styles {
        if st.base.as_deref() == Some(target) {
            users.insert(format!("style:{}", st.name));
        }
    }
    for c in &file.components {
        let hit = Node::walk(&c.view).any(|n| match n {
            Node::Element { attrs, .. } => attrs.iter().any(|a| {
                a.name == "style" && collect_ident_refs(&a.value).iter().any(|id| id == target)
                    || matches!(&a.value, Expr::Str(s, _) if a.name == "style" && s == target)
            }),
            _ => false,
        });
        if hit {
            users.insert(format!("component:{}", c.name));
        }
    }
    users.into_iter().collect()
}

fn find_source_users(file: &File, target: &str) -> Vec<String> {
    let mut users = BTreeSet::new();
    for c in &file.components {
        for r in &c.resources {
            if r.source == target {
                users.insert(format!("{}.resource:{}", c.name, r.name));
            }
        }
        for a in &c.actions {
            let mut sends = BTreeSet::new();
            collect_sent_sources(&a.body, &mut sends);
            if sends.contains(target) {
                users.insert(format!("{}.action:{}", c.name, a.name));
            }
        }
    }
    users.into_iter().collect()
}

fn collect_sent_sources(stmts: &[Stmt], out: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            Stmt::Send { source, .. } => {
                out.insert(source.clone());
            }
            Stmt::If {
                then, otherwise, ..
            } => {
                collect_sent_sources(then, out);
                collect_sent_sources(otherwise, out);
            }
            Stmt::Match { some, none, .. } => {
                collect_sent_sources(&some.1, out);
                collect_sent_sources(none, out);
            }
            Stmt::MatchArms { arms, .. } => {
                for arm in arms {
                    collect_sent_sources(&arm.body, out);
                }
            }
            _ => {}
        }
    }
}

fn collect_action_footprint(
    c: &Component,
    stmts: &[Stmt],
    writes: &mut BTreeSet<String>,
    reads: &mut BTreeSet<String>,
    refreshes: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
) {
    for s in stmts {
        match s {
            Stmt::Assign { target, expr, .. } => {
                writes.insert(target.clone());
                reads.extend(collect_ident_refs(expr));
            }
            Stmt::Send { target, args, .. } => {
                writes.insert(format!("mutation:{target}"));
                for a in args {
                    reads.extend(collect_ident_refs(a));
                }
            }
            Stmt::Refresh { target, .. } => {
                refreshes.insert(target.clone());
            }
            Stmt::Let { expr, .. } => {
                reads.extend(collect_ident_refs(expr));
            }
            Stmt::Command { name, args, .. } => {
                for a in args {
                    reads.extend(collect_ident_refs(a));
                }
                if let Some(callee) = c.actions.iter().find(|a| a.name == *name) {
                    if visited.insert(callee.name.clone()) {
                        collect_action_footprint(
                            c,
                            &callee.body,
                            writes,
                            reads,
                            refreshes,
                            visited,
                        );
                    }
                }
            }
            Stmt::Call {
                action, args, body, ..
            } => {
                for a in args {
                    reads.extend(collect_ident_refs(a));
                }
                if !body.is_empty() {
                    collect_action_footprint(c, body, writes, reads, refreshes, visited);
                } else if let Some(callee) = c.actions.iter().find(|a| a.name == *action) {
                    if visited.insert(callee.name.clone()) {
                        collect_action_footprint(
                            c,
                            &callee.body,
                            writes,
                            reads,
                            refreshes,
                            visited,
                        );
                    }
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                reads.extend(collect_ident_refs(cond));
                collect_action_footprint(c, then, writes, reads, refreshes, visited);
                collect_action_footprint(c, otherwise, writes, reads, refreshes, visited);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                reads.extend(collect_ident_refs(subject));
                collect_action_footprint(c, &some.1, writes, reads, refreshes, visited);
                collect_action_footprint(c, none, writes, reads, refreshes, visited);
            }
            Stmt::MatchArms { subject, arms, .. } => {
                reads.extend(collect_ident_refs(subject));
                for arm in arms {
                    collect_action_footprint(c, &arm.body, writes, reads, refreshes, visited);
                }
            }
        }
    }
}

/// Transitive downstream readers of `target` within component `c` plus cross-component
/// `provide` -> `inject` edges.
fn component_blast_radius(
    c: &Component,
    target: &str,
    injectors_of: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let mut visited = BTreeSet::new();
    let mut queue = vec![target.to_string()];
    let mut blast = BTreeSet::new();
    while let Some(sym) = queue.pop() {
        if !visited.insert(sym.clone()) {
            continue;
        }
        for d in &c.derives {
            if collect_ident_refs(&d.expr).iter().any(|n| n == &sym) {
                blast.insert(format!("{}.derive:{}", c.name, d.name));
                queue.push(d.name.clone());
            }
        }
        for r in &c.resources {
            if r.args
                .iter()
                .chain(&r.gate)
                .any(|e| collect_ident_refs(e).iter().any(|n| n == &sym))
            {
                blast.insert(format!("{}.resource:{}", c.name, r.name));
                queue.push(r.name.clone());
            }
        }
        for b in &c.provides {
            if collect_ident_refs(&b.expr).iter().any(|n| n == &sym) {
                blast.insert(format!("{}.provide:{}", c.name, b.name));
                if let Some(injs) = injectors_of.get(&b.name) {
                    for inj_comp in injs {
                        blast.insert(format!("{inj_comp}.inject:{}", b.name));
                    }
                }
            }
        }
        if component_readers(c, &sym).iter().any(|r| r == "view") {
            blast.insert(format!("{}.view", c.name));
        }
    }
    blast.into_iter().collect()
}

fn collect_ident_refs(expr: &Expr) -> Vec<String> {
    let mut names = BTreeSet::new();
    for sub in expr.walk() {
        match sub {
            Expr::Ident(n, _) => {
                names.insert(n.clone());
            }
            Expr::Call(n, _, _) => {
                names.insert(n.clone());
            }
            _ => {}
        }
    }
    names.into_iter().collect()
}

fn stmts_assign(stmts: &[Stmt], target: &str) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign { target: t, .. } => t == target,
        Stmt::If {
            then, otherwise, ..
        } => stmts_assign(then, target) || stmts_assign(otherwise, target),
        Stmt::Match { some, none, .. } => {
            stmts_assign(&some.1, target) || stmts_assign(none, target)
        }
        Stmt::MatchArms { arms, .. } => arms.iter().any(|a| stmts_assign(&a.body, target)),
        _ => false,
    })
}

fn component_readers(c: &contract_syntax::Component, target: &str) -> Vec<String> {
    let mut readers = Vec::new();
    for d in &c.derives {
        if collect_ident_refs(&d.expr).iter().any(|n| n == target) {
            readers.push(format!("derive:{}", d.name));
        }
    }
    for r in &c.resources {
        if r.args
            .iter()
            .chain(&r.gate)
            .any(|e| collect_ident_refs(e).iter().any(|n| n == target))
        {
            readers.push(format!("resource:{}", r.name));
        }
    }
    for p in &c.provides {
        if collect_ident_refs(&p.expr).iter().any(|n| n == target) {
            readers.push(format!("provide:{}", p.name));
        }
    }
    for t in &c.tasks {
        if t.timer.1 == target
            || collect_ident_refs(&t.timer.0).iter().any(|n| n == target)
            || t.gate
                .iter()
                .chain(&t.key)
                .any(|e| collect_ident_refs(e).iter().any(|n| n == target))
        {
            readers.push(format!("task:{}", t.name));
        }
    }
    for a in &c.actions {
        if a.name != target {
            let mut w = BTreeSet::new();
            let mut r = BTreeSet::new();
            let mut rf = BTreeSet::new();
            collect_action_footprint(c, &a.body, &mut w, &mut r, &mut rf, &mut BTreeSet::new());
            if r.contains(target) || rf.contains(target) {
                readers.push(format!("action:{}", a.name));
            }
        }
    }
    if Node::walk(&c.view).any(|n| match n {
        Node::Element {
            positional, attrs, ..
        } => positional
            .iter()
            .chain(attrs.iter().map(|a| &a.value))
            .any(|e| collect_ident_refs(e).iter().any(|id| id == target)),
        Node::Use { args, .. } => args
            .iter()
            .any(|a| collect_ident_refs(&a.value).iter().any(|id| id == target)),
        Node::When { cond, .. } => collect_ident_refs(cond).iter().any(|id| id == target),
        Node::Each { list, key, .. } => {
            collect_ident_refs(list).iter().any(|id| id == target)
                || collect_ident_refs(key).iter().any(|id| id == target)
        }
        Node::Match { subject, .. } | Node::MatchArms { subject, .. } => {
            collect_ident_refs(subject).iter().any(|id| id == target)
        }
        Node::Let { value, .. } => collect_ident_refs(value).iter().any(|id| id == target),
        Node::WithStyle { attrs, .. } => attrs
            .iter()
            .any(|a| collect_ident_refs(&a.value).iter().any(|id| id == target)),
        Node::Section { attrs, .. } => attrs
            .iter()
            .any(|a| collect_ident_refs(&a.value).iter().any(|id| id == target)),
        Node::Children { .. } | Node::Empty(_) | Node::Slot { .. } | Node::Hole(_) => false,
    }) {
        readers.push("view".to_string());
    }
    readers
}
