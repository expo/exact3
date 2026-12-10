//! Multi-file `preview` discovery and hostless layout + accessibility verification
//! (`LLP 1223.003` D3).
//!
//! Previews emit `0 B` into shipped `Plan` binaries (`P9`). Under `--verify`, each
//! `preview` block is compiled into a throwaway synthetic root component (with optional
//! `provide { ... }` bindings and synthesized noop action stubs for omitted action props),
//! booted on `crate::bake::BakedSession` with `Kernel::with_monospace()`, configured for
//! the preview's `(width, height)`, `scheme`, `text-scale`, `reduced-motion`, and
//! deterministic `now` clock, laid out via [`crate::lint_at`], and checked for
//! accessibility labels and overflows.

use crate::bake::{BakedSession, BootOptions, ViewId};
use crate::CompileError;
use contract_syntax::{
    Action, Attr, Component, Expr, File, Node, Param, PreviewDecl, Span, TypeExpr,
};
use contract_types::{Ty, Types};
use exact_data_seam::{DataError, DataSource};
use exact_kernel_style::style_tree::{StyleNodeRef, StyleTree};
use exact_kernel_style::{Display, NodeType, PropId};
use exact_plan_analysis::viewport::{Preferences, Viewport};
use std::collections::BTreeSet;
use std::path::Path;

/// Inert `DataSource` for hostless preview verification: previews supply data through
/// props and `provide { ... }` rather than live host calls.
struct InertPreviewData;

impl DataSource for InertPreviewData {
    fn query(
        &mut self,
        source: &str,
        _args: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, DataError> {
        Err(DataError::Unavailable(format!(
            "preview cannot query live data source `{source}`"
        )))
    }
}

/// Validated preview environment options.
#[derive(Debug, Clone)]
struct PreviewOptions {
    width: f32,
    height: f32,
    scheme: String,
    text_scale: f64,
    reduced_motion: bool,
    now: f64,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        Self {
            width: crate::LINT_VIEWPORT.0,
            height: crate::LINT_VIEWPORT.1,
            scheme: "light".to_string(),
            text_scale: 1.0,
            reduced_motion: false,
            now: 0.0,
        }
    }
}

impl PreviewOptions {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "width": self.width,
            "height": self.height,
            "scheme": self.scheme,
            "text-scale": self.text_scale,
            "reduced-motion": self.reduced_motion,
            "now": self.now,
        })
    }
}

/// Multi-file preview listing without executing layout (`contract previews <entry> --json`).
pub fn previews_path_json(
    path: &Path,
    filter: Option<&str>,
    stdin_src: Option<&str>,
) -> Result<serde_json::Value, Vec<CompileError>> {
    let (file, srcs, app_root) = load_multifile(path, stdin_src)?;
    let items: Vec<serde_json::Value> = file
        .previews()
        .iter()
        .filter(|p| filter.is_none_or(|f| p.name.contains(f)))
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
            let provides: Vec<String> = p.provides.iter().map(|b| b.name.clone()).collect();
            serde_json::json!({
                "name": p.name,
                "file": file_for_span(&srcs, &app_root, p.span),
                "line": p.span.line,
                "options": opts,
                "provides": provides,
                "components": components,
            })
        })
        .collect();
    Ok(serde_json::json!({ "previews": items }))
}

/// Multi-file hostless preview verification (`contract previews <entry> --verify --json`).
///
/// Returns `{ "previews": [...], "ok": bool }`; each preview reports deterministic
/// scene facts (`node_count`, `a11y_tree`, `overflows`) and any option/compile/layout/a11y
/// diagnostics.
pub fn verify_previews_path_json(
    path: &Path,
    filter: Option<&str>,
    stdin_src: Option<&str>,
) -> Result<serde_json::Value, Vec<CompileError>> {
    let (file, srcs, app_root) = load_multifile(path, stdin_src)?;
    let mut normalized_base = file.clone();
    let _ = contract_syntax::normalize_merged(&mut normalized_base);
    let base_checked =
        contract_types::check_all(&normalized_base, false, contract_lower::tags::style, None).ok();
    let base_types = base_checked.as_ref().map(|c| &c.types);
    let mut results = Vec::new();
    let mut all_ok = true;

    for p in file.previews() {
        if let Some(f) = filter {
            if !p.name.contains(f) {
                continue;
            }
        }
        let item = verify_one_preview(&file, base_types, &srcs, &app_root, p);
        if item["status"].as_str() != Some("ok") {
            all_ok = false;
        }
        results.push(item);
    }

    Ok(serde_json::json!({
        "previews": results,
        "ok": all_ok,
    }))
}

fn load_multifile(
    path: &Path,
    stdin_src: Option<&str>,
) -> Result<(File, crate::sources::Sources, std::path::PathBuf), Vec<CompileError>> {
    let src = match stdin_src {
        Some(s) => s.to_string(),
        None => std::fs::read_to_string(path).map_err(|e| {
            vec![CompileError {
                pass: "use",
                id: "contract-unreadable".into(),
                message: format!("{}: {e}", path.display()),
                span: Span::default(),
                file: Some(path.into()),
                related: Box::new([]),
            }]
        })?,
    };
    let app_root = crate::app_root(path)?;
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let overlays: Vec<(std::path::PathBuf, String)> = if stdin_src.is_some() {
        if canonical == path {
            vec![(path.to_path_buf(), src.clone())]
        } else {
            vec![(canonical, src.clone()), (path.to_path_buf(), src.clone())]
        }
    } else {
        Vec::new()
    };

    let mut cx = crate::cx::CompileCx::empty();
    for (p, t) in overlays {
        cx.contract_overlays
            .insert(p, std::sync::Arc::<str>::from(t));
    }
    let mut refused = crate::sources::Refused::default();
    let (file, srcs) =
        crate::sources::load_partial_in(&mut cx, path, &src, &app_root, &mut refused)?;
    if !refused.errors.is_empty() {
        return Err(refused.errors);
    }
    Ok((file, srcs, app_root))
}

fn file_for_span(srcs: &crate::sources::Sources, app_root: &Path, span: Span) -> String {
    srcs.paths()
        .get(span.source_id as usize)
        .map(|p| {
            p.strip_prefix(app_root)
                .map(|r| r.to_string_lossy().to_string())
                .unwrap_or_else(|_| p.to_string_lossy().to_string())
        })
        .unwrap_or_default()
}

fn parse_preview_options(p: &PreviewDecl) -> (PreviewOptions, Vec<serde_json::Value>) {
    let mut opts = PreviewOptions::default();
    let mut diags = Vec::new();
    for attr in &p.options {
        match attr.name.as_str() {
            "width" => match &attr.value {
                Expr::Number(n, _) if n.is_finite() && *n > 0.0 => opts.width = *n as f32,
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `width` must be a finite positive number",
                    attr.span,
                )),
            },
            "height" => match &attr.value {
                Expr::Number(n, _) if n.is_finite() && *n > 0.0 => opts.height = *n as f32,
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `height` must be a finite positive number",
                    attr.span,
                )),
            },
            "scheme" => match &attr.value {
                Expr::Str(s, _) if matches!(s.as_str(), "light" | "dark") => {
                    opts.scheme = s.clone()
                }
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `scheme` must be `\"light\"` or `\"dark\"`",
                    attr.span,
                )),
            },
            "text-scale" => match &attr.value {
                Expr::Number(n, _) if n.is_finite() && *n > 0.0 => opts.text_scale = *n,
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `text-scale` must be a finite positive number",
                    attr.span,
                )),
            },
            "reduced-motion" => match &attr.value {
                Expr::Bool(b, _) => opts.reduced_motion = *b,
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `reduced-motion` must be a boolean (`true` or `false`)",
                    attr.span,
                )),
            },
            "now" => match &attr.value {
                Expr::Number(n, _) if n.is_finite() => opts.now = *n,
                _ => diags.push(preview_diag(
                    "preview-invalid-option",
                    "preview option `now` must be a finite epoch millisecond number",
                    attr.span,
                )),
            },
            other => diags.push(preview_diag(
                "preview-unknown-option",
                &format!(
                    "unknown preview option `{other}`: expected `width`, `height`, `scheme`, `text-scale`, `reduced-motion`, or `now`"
                ),
                attr.span,
            )),
        }
    }
    (opts, diags)
}

fn preview_diag(id: &str, message: &str, span: Span) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "message": message,
        "line": span.line,
        "col": span.col,
    })
}

fn verify_one_preview(
    base_file: &File,
    base_types: Option<&Types>,
    srcs: &crate::sources::Sources,
    app_root: &Path,
    p: &PreviewDecl,
) -> serde_json::Value {
    let file_str = file_for_span(srcs, app_root, p.span);
    let (opts, mut diags) = parse_preview_options(p);
    if !diags.is_empty() {
        return serde_json::json!({
            "name": p.name,
            "file": file_str,
            "line": p.span.line,
            "options": opts.to_json(),
            "status": "error",
            "diagnostics": diags,
            "node_count": 0,
            "a11y_tree": [],
            "overflows": [],
        });
    }

    let synth = build_preview_file(base_file, base_types, p);
    let plan = match compile_preview_plan(&synth, srcs) {
        Ok(plan) => plan,
        Err(errs) => {
            for e in errs {
                diags.push(serde_json::json!({
                    "id": e.id,
                    "message": e.message,
                    "line": e.span.line,
                    "col": e.span.col,
                }));
            }
            return serde_json::json!({
                "name": p.name,
                "file": file_str,
                "line": p.span.line,
                "options": opts.to_json(),
                "status": "error",
                "diagnostics": diags,
                "node_count": 0,
                "a11y_tree": [],
                "overflows": [],
            });
        }
    };

    let viewport = Viewport {
        preferences: Preferences {
            dark: opts.scheme == "dark",
            reduced_motion: opts.reduced_motion,
            ..Preferences::default()
        },
        ..Viewport::sized(opts.width as f64, opts.height as f64)
    };
    let mut runner = match BakedSession::boot(
        plan,
        InertPreviewData,
        BootOptions {
            viewport,
            url: "/".into(),
            ..BootOptions::default()
        },
    ) {
        Ok(r) => r,
        Err(e) => {
            diags.push(preview_diag(
                "preview-boot",
                &format!("preview failed to boot: {e:?}"),
                p.span,
            ));
            return serde_json::json!({
                "name": p.name,
                "file": file_str,
                "line": p.span.line,
                "options": opts.to_json(),
                "status": "error",
                "diagnostics": diags,
                "node_count": 0,
                "a11y_tree": [],
                "overflows": [],
            });
        }
    };

    if let Err(e) = runner.set_time(opts.now, 0.0) {
        diags.push(preview_diag(
            "preview-clock",
            &format!("failed to set deterministic preview clock: {e:?}"),
            p.span,
        ));
    }
    if (opts.text_scale - 1.0).abs() > f64::EPSILON {
        if let Err(e) = runner.set_root_font_size(16.0 * opts.text_scale) {
            diags.push(preview_diag(
                "preview-text-scale",
                &format!("failed to apply preview text-scale: {e:?}"),
                p.span,
            ));
        }
    }

    if let Some(line) = runner.journal().find(|l| l.contains(" trapped Trap(")) {
        diags.push(preview_diag("bake-binding-trap", line, p.span));
    }

    if let Err(err) = crate::lint_at(&mut runner, (opts.width, opts.height), true) {
        match err {
            crate::BakeError::Lint { id, message, .. } => {
                diags.push(preview_diag(id, &message, p.span));
            }
            other => {
                diags.push(preview_diag("preview-lint", &format!("{other:?}"), p.span));
            }
        }
    }

    let ids = runner.preorder_ids();
    let node_count = ids.len();
    let (a11y_tree, a11y_diags) = inspect_a11y(&runner, &ids, p.span);
    diags.extend(a11y_diags);
    let overflows = inspect_overflows(&runner, &ids, opts.width);

    let status = if diags.is_empty() { "ok" } else { "error" };
    serde_json::json!({
        "name": p.name,
        "file": file_str,
        "line": p.span.line,
        "options": opts.to_json(),
        "status": status,
        "diagnostics": diags,
        "node_count": node_count,
        "a11y_tree": a11y_tree,
        "overflows": overflows,
    })
}

/// Synthesize a throwaway root component (`__PreviewRoot`) wrapping `p.body` and `p.provides`,
/// supplying noop action stubs for any omitted `action(...)` props/injects and neutralizing
/// route-only `chrome` refusals.
fn build_preview_file(base_file: &File, base_types: Option<&Types>, p: &PreviewDecl) -> File {
    let mut synth = base_file.clone();
    if let Some(vn) = synth.names.vnext_mut_if_present() {
        vn.asserts.clear();
        vn.assert_scenarios.clear();
        vn.previews.clear();
        vn.app = None;
        vn.chrome.clear();
    }

    let mut stub_actions: Vec<Action> = Vec::new();
    let mut provides = p.provides.clone();
    let mut body = p.body.clone();
    let mut provided_names: BTreeSet<String> = provides.iter().map(|b| b.name.clone()).collect();

    fill_omitted_action_props(
        base_file,
        base_types,
        &mut body,
        &mut stub_actions,
        &mut provides,
        &mut provided_names,
    );

    // Keep only components transitively referenced by `p.body` so the app's original
    // root (which may own `resource`s, `mutation`s, `task`s, and `routes`) does not fail
    // child-component rules when `__PreviewRoot` is inserted at index 0.
    let mut needed: BTreeSet<String> = BTreeSet::new();
    let mut worklist: Vec<String> = Node::walk(&body)
        .filter_map(|n| match n {
            Node::Use { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    while let Some(cname) = worklist.pop() {
        if !needed.insert(cname.clone()) {
            continue;
        }
        if let Some(c) = base_file.components.iter().find(|c| c.name == cname) {
            for n in Node::walk(&c.view) {
                if let Node::Use { name, .. } = n {
                    if !needed.contains(name) {
                        worklist.push(name.clone());
                    }
                }
            }
        }
    }
    synth.components.retain(|c| needed.contains(&c.name));
    synth.routes = None;
    synth.tests.clear();
    synth.properties.clear();

    let root_resources: Vec<_> = base_file
        .components
        .first()
        .map(|orig_root| {
            orig_root
                .resources
                .iter()
                .filter(|r| r.name == contract_syntax::EXACT_RM_RESOURCE)
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let root = Component {
        name: "__PreviewRoot".to_string(),
        props: Vec::new(),
        injects: Vec::new(),
        provides,
        slot: false,
        states: Vec::new(),
        persist: Vec::new(),
        derives: Vec::new(),
        resources: root_resources,
        mutations: Vec::new(),
        actions: stub_actions,
        tasks: Vec::new(),
        sequences: Vec::new(),
        tools: Vec::new(),
        requires: Vec::new(),
        properties: Vec::new(),
        view: body,
        params: Default::default(),
        anatomy: Default::default(),
        members: Default::default(),
        span: p.span,
    };
    synth.components.insert(0, root);
    synth
}

trait VNextOptMut {
    fn vnext_mut_if_present(&mut self) -> Option<&mut contract_syntax::ast::vnext::VNextSyntax>;
}

impl VNextOptMut for contract_syntax::NameSpans {
    fn vnext_mut_if_present(&mut self) -> Option<&mut contract_syntax::ast::vnext::VNextSyntax> {
        if self.vnext().is_some() {
            Some(self.vnext_mut())
        } else {
            None
        }
    }
}

fn fill_omitted_action_props(
    base_file: &File,
    base_types: Option<&Types>,
    nodes: &mut [Node],
    stub_actions: &mut Vec<Action>,
    provides: &mut Vec<contract_syntax::Binding>,
    provided_names: &mut BTreeSet<String>,
) {
    for node in nodes.iter_mut() {
        match node {
            Node::Use {
                name,
                args,
                children,
                span,
            } => {
                if let Some((ci, target_c)) = base_file
                    .components
                    .iter()
                    .enumerate()
                    .find(|(_, c)| c.name == *name)
                {
                    let target_t = base_types.and_then(|t| t.components.get(ci));
                    for (pi, prop) in target_c.props.iter().enumerate() {
                        let is_action = matches!(prop.ty, Some(TypeExpr::Action(..)))
                            || matches!(
                                target_t.and_then(|t| t.props.get(pi)),
                                Some(Ty::Action(_))
                            );
                        if !is_action || args.iter().any(|a| a.name == prop.name) {
                            continue;
                        }
                        let stub_name = format!("__preview_noop_{}", stub_actions.len());
                        let params = stub_params_for_action(
                            prop.ty.as_ref(),
                            target_t.and_then(|t| t.props.get(pi)),
                            *span,
                        );
                        stub_actions.push(Action {
                            name: stub_name.clone(),
                            params,
                            requires: Vec::new(),
                            body: Vec::new(),
                            span: *span,
                        });
                        args.push(Attr {
                            name: prop.name.clone(),
                            value: Expr::Ident(stub_name, *span),
                            written: false,
                            span: *span,
                        });
                    }
                    // Stub omitted `inject`ed actions so injected screens can be previewed cleanly.
                    for (ii, inj) in target_c.injects.iter().enumerate() {
                        if provided_names.contains(&inj.name) {
                            continue;
                        }
                        let inj_ty = target_t.and_then(|t| t.props.get(target_c.props.len() + ii));
                        let is_action = matches!(inj.ty, Some(TypeExpr::Action(..)))
                            || matches!(inj_ty, Some(Ty::Action(_)));
                        if !is_action {
                            continue;
                        }
                        let stub_name = format!("__preview_noop_{}", stub_actions.len());
                        let params = stub_params_for_action(inj.ty.as_ref(), inj_ty, *span);
                        stub_actions.push(Action {
                            name: stub_name.clone(),
                            params,
                            requires: Vec::new(),
                            body: Vec::new(),
                            span: *span,
                        });
                        provided_names.insert(inj.name.clone());
                        provides.push(contract_syntax::Binding {
                            name: inj.name.clone(),
                            expr: Expr::Ident(stub_name, *span),
                            span: *span,
                        });
                    }
                }
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    children,
                    stub_actions,
                    provides,
                    provided_names,
                );
            }
            Node::Element { children, .. }
            | Node::Each { body: children, .. }
            | Node::Let { body: children, .. }
            | Node::WithStyle { body: children, .. }
            | Node::Section { body: children, .. } => {
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    children,
                    stub_actions,
                    provides,
                    provided_names,
                );
            }
            Node::When {
                then, otherwise, ..
            } => {
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    then,
                    stub_actions,
                    provides,
                    provided_names,
                );
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    otherwise,
                    stub_actions,
                    provides,
                    provided_names,
                );
            }
            Node::Match { some, none, .. } => {
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    &mut some.1,
                    stub_actions,
                    provides,
                    provided_names,
                );
                fill_omitted_action_props(
                    base_file,
                    base_types,
                    none,
                    stub_actions,
                    provides,
                    provided_names,
                );
            }
            Node::MatchArms { arms, .. } => {
                for arm in arms {
                    fill_omitted_action_props(
                        base_file,
                        base_types,
                        &mut arm.body,
                        stub_actions,
                        provides,
                        provided_names,
                    );
                }
            }
            Node::Children { .. } | Node::Empty(_) | Node::Slot { .. } | Node::Hole(_) => {}
        }
    }
}

fn stub_params_for_action(
    declared: Option<&TypeExpr>,
    inferred: Option<&Ty>,
    span: Span,
) -> Vec<Param> {
    if let Some(TypeExpr::Action(Some(tys), _)) = declared {
        return tys
            .iter()
            .enumerate()
            .map(|(i, ty)| Param {
                name: format!("_p{i}"),
                ty: Some(ty.clone()),
                span,
            })
            .collect();
    }
    if let Some(Ty::Action(Some(tys))) = inferred {
        return tys
            .iter()
            .enumerate()
            .filter_map(|(i, ty)| {
                ty_to_type_expr(ty, span).map(|te| Param {
                    name: format!("_p{i}"),
                    ty: Some(te),
                    span,
                })
            })
            .collect();
    }
    Vec::new()
}

fn ty_to_type_expr(ty: &Ty, span: Span) -> Option<TypeExpr> {
    match ty {
        Ty::Number => Some(TypeExpr::Named("number".into(), span)),
        Ty::String => Some(TypeExpr::Named("string".into(), span)),
        Ty::Bool => Some(TypeExpr::Named("bool".into(), span)),
        Ty::Record(name) | Ty::TaggedEnum(name) => Some(TypeExpr::Named(name.clone(), span)),
        Ty::List(inner) => Some(TypeExpr::List(
            Box::new(ty_to_type_expr(inner, span)?),
            span,
        )),
        Ty::Option(inner) => Some(TypeExpr::Option(
            Box::new(ty_to_type_expr(inner, span)?),
            span,
        )),
        Ty::Enum(vals) => Some(TypeExpr::Enum(vals.clone(), span)),
        _ => None,
    }
}

fn compile_preview_plan(
    synth: &File,
    srcs: &crate::sources::Sources,
) -> Result<exact_plan::Plan, Vec<CompileError>> {
    let mut normalized = synth.clone();
    contract_syntax::normalize_merged(&mut normalized)
        .map_err(|e| vec![srcs.resolve(CompileError::from(e))])?;
    let checked = contract_types::check_all(&normalized, false, contract_lower::tags::style, None)
        .map_err(|errs| {
            errs.into_iter()
                .map(|e| srcs.resolve(CompileError::from(e)))
                .collect::<Vec<_>>()
        })?;
    let analyzed = contract_analyze::check_all(&checked).map_err(|errs| {
        errs.into_iter()
            .map(|e| srcs.resolve(CompileError::from(e)))
            .collect::<Vec<_>>()
    })?;
    let (plan, _) = contract_lower::lower_all(
        &checked,
        &analyzed,
        None,
        contract_lower::CaptureSites::None,
        contract_lower::Profile::Web,
        None,
    )
    .map_err(|errs| {
        errs.into_iter()
            .map(|e| srcs.resolve(CompileError::from(e)))
            .collect::<Vec<_>>()
    })?;
    Ok(plan)
}

fn read_text_runs(tree: &StyleTree, id: ViewId) -> String {
    let mut out = String::new();
    let Some(node) = tree.node(id) else {
        return out;
    };
    if let Some(t) = node.props.str(PropId::Text) {
        out.push_str(t);
    }
    for child in node.children() {
        if tree
            .node(child)
            .is_some_and(|c| c.node_type == NodeType::Text)
        {
            out.push_str(&read_text_runs(tree, child));
        }
    }
    out
}

fn inspect_a11y(
    runner: &BakedSession,
    ids: &[ViewId],
    preview_span: Span,
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let tree_nodes = runner.tree();
    let mut tree = Vec::new();
    let mut diags = Vec::new();
    for &id in ids {
        let Some(node) = tree_nodes.node(id) else {
            continue;
        };
        if is_hidden(tree_nodes, node) {
            continue;
        }
        let frame = runner.frame(id);
        let role = node
            .props
            .str(PropId::AccessibilityRole)
            .map(str::to_string);
        let test_id = node.props.str(PropId::TestId).map(str::to_string);
        let explicit_label = node
            .props
            .str(PropId::AccessibilityLabel)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let text_label = match node.node_type {
            NodeType::Text => {
                let s = read_text_runs(tree_nodes, node.id);
                (!s.trim().is_empty()).then_some(s)
            }
            _ => {
                let s = collect_descendant_text(tree_nodes, node.id);
                (!s.trim().is_empty()).then_some(s)
            }
        };
        let label = explicit_label
            .clone()
            .or_else(|| {
                node.props
                    .str(PropId::Title)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                node.props
                    .str(PropId::Placeholder)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
            })
            .or(text_label);

        let interactive = matches!(node.node_type, NodeType::Pressable | NodeType::TextInput)
            || (node.node_type == NodeType::Control
                && matches!(
                    node.props.str(PropId::Type),
                    Some("button" | "checkbox" | "radio" | "range" | "switch" | "select")
                ))
            || matches!(
                role.as_deref(),
                Some("button" | "link" | "tab" | "radio" | "checkbox")
            );

        if interactive && label.is_none() {
            let at = test_id
                .as_deref()
                .map(|t| format!("`{}` testId=\"{t}\"", node.node_type.name()))
                .unwrap_or_else(|| format!("`{}` #{}", node.node_type.name(), node.id));
            diags.push(preview_diag(
                "preview-a11y-empty-label",
                &format!(
                    "{at} has no accessible label (no text, `aria-label`, or `a11y-merge=true` content)"
                ),
                preview_span,
            ));
        }

        if interactive
            || role.is_some()
            || explicit_label.is_some()
            || test_id.is_some()
            || node.node_type == NodeType::Text
        {
            tree.push(serde_json::json!({
                "type": node.node_type.name(),
                "role": role,
                "testId": test_id,
                "label": label,
                "frame": {
                    "x": round1(frame.x),
                    "y": round1(frame.y),
                    "w": round1(frame.width),
                    "h": round1(frame.height),
                },
            }));
        }
    }
    (tree, diags)
}

fn collect_descendant_text(tree: &StyleTree, id: ViewId) -> String {
    let mut parts = Vec::new();
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        let Some(node) = tree.node(cur) else {
            continue;
        };
        if cur != id && is_hidden(tree, node) {
            continue;
        }
        if node.node_type == NodeType::Text {
            let t = read_text_runs(tree, cur);
            if !t.trim().is_empty() {
                parts.push(t.trim().to_string());
            }
            continue;
        }
        if cur != id {
            if let Some(lbl) = node
                .props
                .str(PropId::AccessibilityLabel)
                .filter(|s| !s.trim().is_empty())
            {
                parts.push(lbl.trim().to_string());
                continue;
            }
        }
        let mut kids = node.children();
        kids.reverse();
        stack.extend(kids);
    }
    parts.join(" ")
}

fn inspect_overflows(
    runner: &BakedSession,
    ids: &[ViewId],
    viewport_width: f32,
) -> Vec<serde_json::Value> {
    let tree = runner.tree();
    let mut overflows = Vec::new();
    for &id in ids {
        let Some(node) = tree.node(id) else {
            continue;
        };
        if is_hidden(tree, node) || inside_scroll(tree, node) {
            continue;
        }
        let frame = runner.frame(id);
        let right = frame.x + frame.width;
        if right > viewport_width + 1.0 && frame.width > 0.0 {
            let test_id = node.props.str(PropId::TestId).map(str::to_string);
            overflows.push(serde_json::json!({
                "type": node.node_type.name(),
                "testId": test_id,
                "right": round1(right),
                "viewportWidth": round1(viewport_width),
            }));
        }
    }
    overflows
}

fn inside_scroll(tree: &StyleTree, node: StyleNodeRef<'_>) -> bool {
    let mut at = node.parent.and_then(|p| tree.node(p));
    while let Some(n) = at {
        if matches!(n.node_type, NodeType::ScrollView | NodeType::List) {
            return true;
        }
        at = n.parent.and_then(|p| tree.node(p));
    }
    false
}

fn is_hidden(tree: &StyleTree, node: StyleNodeRef<'_>) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if matches!(n.style.display, Display::None) {
            return true;
        }
        at = n.parent.and_then(|p| tree.node(p));
    }
    false
}

fn round1(v: f32) -> f64 {
    ((v as f64) * 10.0).round() / 10.0
}
