//! A syntax tree to a plan, by the compiler's own passes in the order
//! `contract::compile` runs them after parsing a text with no path: the
//! parameter and token rewrites, the text profile's admission (file
//! pickers and orientation locks), routes, types, analysis, lowering and
//! the unused-component lint, with the lowering lint reported beside a type
//! or analysis refusal. Both surfaces reach the plan through this one
//! function; tests hold its plan byte-equal, and its refusals equal, to the
//! canonical compiler's for Contract texts.

use contract::CompileError;
use contract_syntax::{Expr, File, Node, Span, Stmt};
use exact_plan::Plan;

/// Check, analyse and lower `file`, reporting every refusal of the first
/// pass that refuses.
pub fn compile(mut file: File) -> Result<Plan, Vec<CompileError>> {
    let one = |e: CompileError| vec![e];
    contract_syntax::resolve_clock_timelines(&mut file).map_err(|e| one(e.into()))?;
    for c in &mut file.components {
        c.params.identity.get_or_insert_with(|| format!("app.contract#{}", c.name));
    }
    let mut refused = contract_lower::params::rewrite(&mut file);
    refused.extend(contract_lower::params::unused(&file));
    if !refused.is_empty() {
        return Err(refused.into_iter().map(CompileError::from).collect());
    }
    let tokens = contract_lower::var_tokens::Tokens::of(None, &[], file.theme.as_ref());
    let found = contract_lower::var_tokens::rewrite(&mut file, &tokens);
    if !found.refused.is_empty() {
        return Err(found.refused.into_iter().map(CompileError::from).collect());
    }
    if let Some(u) = file.uses.first() {
        let names: Vec<&str> = u.names.iter().map(|n| n.name.as_str()).collect();
        return Err(one(CompileError {
            pass: "use",
            id: "contract-use-unresolved".into(),
            message: format!("`use {} from \"{}\"` needs this file's own path to resolve: compile it with `contract build <file>` (`compile_path`)", names.join(", "), u.path),
            span: u.span,
            file: None,
            related: Box::new([]),
        }));
    }
    admit(&file)?;
    contract_analyze::check_routes_root(&file, true).map_err(|e| one(e.into()))?;
    // A type or analysis refusal carries what lowering's lint finds
    // without them (tags, attribute names, literal values), as the
    // compiler reports it.
    let with_lint = |all: Vec<CompileError>| {
        let lint = contract_lower::lint(&file).into_iter().map(CompileError::from);
        contract::cap_diagnostics(all.into_iter().chain(lint).collect())
    };
    let checked = contract_types::check_all(&file, false, contract_lower::tags::style, None)
        .map_err(|all| with_lint(all.into_iter().map(CompileError::from).collect()))?;
    contract_lower::check_collection_port(&file).map_err(|e| one(e.into()))?;
    let analysis = contract_analyze::check_all(&checked)
        .map_err(|all| with_lint(all.into_iter().map(CompileError::from).collect()))?;
    let (plan, _) = contract_lower::lower_all(
        &checked,
        &analysis,
        None,
        contract_lower::CaptureSites::None,
        contract_lower::Profile::Web,
        None,
    )
    .map_err(|all| contract::cap_diagnostics(all.into_iter().map(CompileError::from).collect()))?;
    let unused = contract_lower::lint_unused(&file);
    if !unused.is_empty() {
        return Err(contract::cap_diagnostics(
            unused.into_iter().map(CompileError::from).collect(),
        ));
    }
    Ok(plan)
}

/// A Contract text through the same passes.
pub fn compile_contract(text: &str) -> Result<Plan, Vec<CompileError>> {
    let file = contract_syntax::parse(text).map_err(|e| vec![CompileError::from(e)])?;
    compile(file)
}

/// What a text with no app admits (LLP 1069.002 D1, LLP 1133.029 D3): a
/// file input's specific `accept` names media; `showPicker` names a file
/// input's literal id; no `orientationlock` sits inside a `dialog` or
/// popover. The picker's refusals come first, as the compiler's do.
fn admit(file: &File) -> Result<(), Vec<CompileError>> {
    if !file.collections().is_empty() {
        return Ok(());
    }
    let refusal = |id: &str, message: String, span: Span| CompileError {
        pass: "bake",
        id: id.into(),
        message,
        span,
        file: None,
        related: Box::new([]),
    };
    let mut views = Views::default();
    for c in &file.components {
        views.walk(&c.view, false);
    }
    let mut picker = Vec::new();
    if !views.dynamic_id {
        for a in file.components.iter().flat_map(|c| &c.actions) {
            for (id, span) in pickers(&a.body) {
                if !views.ids.contains(&id) {
                    picker.push(refusal("bake-picker-id", format!("showPicker(\"{id}\") names no file input id: give input type=\"file\" id=\"{id}\"; testId is a separate identifier used by tests"), span));
                }
            }
        }
    }
    for (list, span) in &views.accepts {
        for token in contract_lower::controls::accept_tokens(list) {
            if token != "*/*" && !contract_lower::controls::media_accept(&token) {
                picker.push(refusal(
                    "bake-picker-accept",
                    format!(
                        "`accept` names `{token}`, which is neither an image or video type nor one the app opens (the app's `file_handlers` declares no types): {}",
                        contract_lower::controls::PICKER_ADMISSION
                    ),
                    *span,
                ));
            }
        }
    }
    if !picker.is_empty() {
        return Err(picker);
    }
    let locks: Vec<CompileError> = (views.boxed_locks.iter())
        .map(|span| refusal(
            "orientationlock-in-top-layer",
            "`orientationlock` inside a `dialog` or popover holds nothing on any host: whether the box is open is the host's state, not the tree's. A dialog over a locked screen leaves its lock as it is; put the lock on the screen's content".into(),
            *span,
        ))
        .collect();
    match locks.is_empty() {
        true => Ok(()),
        false => Err(locks),
    }
}

/// What the admission reads from the views.
#[derive(Default)]
struct Views {
    /// Each file input's literal `id`.
    ids: Vec<String>,
    /// A file input's `id` is computed, so no literal target is provably absent.
    dynamic_id: bool,
    /// Each file input's literal `accept`.
    accepts: Vec<(String, Span)>,
    /// Each `orientationlock` inside a `dialog` or popover.
    boxed_locks: Vec<Span>,
}

impl Views {
    fn walk(&mut self, nodes: &[Node], boxed: bool) {
        for n in nodes {
            let Node::Element { tag, attrs, children, .. } = n else {
                for list in n.child_lists() {
                    self.walk(list, boxed);
                }
                continue;
            };
            if contract_syntax::input_control(tag, attrs) == Some("file") {
                for a in attrs.iter().filter(|a| a.name == "accept") {
                    if let Expr::Str(list, _) = &a.value {
                        self.accepts.push((list.clone(), a.span));
                    }
                }
                match attrs.iter().find(|a| a.name == "id").map(|a| &a.value) {
                    Some(Expr::Str(id, _)) => self.ids.push(id.clone()),
                    Some(_) => self.dynamic_id = true,
                    None => {}
                }
            }
            let boxed = boxed || tag == "dialog" || attrs.iter().any(|a| a.name == "popover");
            if boxed {
                let locks = attrs.iter().filter(|a| a.name == "orientationlock");
                self.boxed_locks.extend(locks.map(|a| a.span));
            }
            self.walk(children, boxed);
        }
    }
}

/// Each `showPicker("id")` in a handler's body, at any depth.
fn pickers(body: &[Stmt]) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    for s in body {
        match s {
            Stmt::Command { name, args, span } if name == "showPicker" => {
                if let Some(Expr::Str(id, _)) = args.first() {
                    out.push((id.clone(), *span));
                }
            }
            Stmt::If { then, otherwise, .. } => {
                out.extend(pickers(then));
                out.extend(pickers(otherwise));
            }
            Stmt::Match { some, none, .. } => {
                out.extend(pickers(&some.1));
                out.extend(pickers(none));
            }
            Stmt::Call { body, .. } => out.extend(pickers(body)),
            _ => {}
        }
    }
    out
}
