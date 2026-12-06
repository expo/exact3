//! The root's `tool` lines (LLP 1111 D2) as the plan's `tools` table, and
//! the checks of D3 and D4a over each tool's reach: its action, the actions
//! that action calls, and the `then` of each mutation they send into.
//!
//! - **`tool-root`**: a tool names a root action, so only the root
//!   declares one. **`tool-duplicate`**, **`tool-action`**: one tool a
//!   name, naming an action of the root.
//! - **`tool-condition-type`**: `fails when` and `available when` are bool.
//! - **`tool-command`**: a command in the reach that D4a neither skips nor
//!   runs acts in the person's name, waits for them or reaches outside the
//!   app. **`tool-reads-command`**: a `reads` tool runs only
//!   `preventDefault` and `stopPropagation` of the run class.

use crate::error::{err_one, LowerError};
use crate::Lowerer;
use contract_syntax::tool::{Consequence, Tool};
use contract_syntax::{Component, Expr, File, Span, Stmt, TemplatePart};
use contract_types::Ty;

/// The commands a call's commit does not run: each moves the person's view
/// (LLP 1111 D4a; the runner's `modules/calls.rs` skips them).
pub const SKIPPED: &[&str] = &[
    "focus",
    "blur",
    "scrollIntoView",
    "selectText",
    "setSelectionRange",
    "fastSeek",
    "load",
    "haptic",
];
/// The commands it runs as a press would.
pub const RUN: &[&str] = &[
    "postMessage",
    "stopSounds",
    "setSounds",
    "preventDefault",
    "stopPropagation",
];

impl Lowerer<'_> {
    /// Each root `tool` line as a row of the plan's `tools` (module doc).
    pub(crate) fn tools(&mut self, file: &File) -> Result<(), Vec<LowerError>> {
        for c in file.components.iter().skip(1) {
            if let Some(t) = c.tools.first() {
                return Err(err_one(
                    "tool-root",
                    format!(
                        "`tool {}` is in component `{}`: a tool names a root action, so only the root component declares one (LLP 1111 D2)",
                        t.name, c.name
                    ),
                    t.span,
                ));
            }
        }
        let root = self.root;
        for (k, t) in root.tools.iter().enumerate() {
            if root.tools[..k].iter().any(|o| o.name == t.name) {
                return Err(err_one(
                    "tool-duplicate",
                    format!("`tool {}` is declared twice", t.name),
                    t.span,
                ));
            }
            let Some(a) = root.actions.iter().position(|x| x.name == t.action.0) else {
                let names: Vec<&str> = root.actions.iter().map(|x| x.name.as_str()).collect();
                return Err(err_one(
                    "tool-action",
                    format!(
                        "`tool {}` runs `{}`, which is not an action of the root component; its actions: {}",
                        t.name,
                        t.action.0,
                        names.join(", ")
                    ),
                    t.action.1,
                ));
            };
            let derive = |clause: &str| {
                let name = Tool::derive(&t.name, clause);
                root.derives.iter().position(|d| d.name == name)
            };
            for clause in ["fails", "available"] {
                let Some(i) = derive(clause) else { continue };
                let ty = &self.types.components[0].derives[i];
                if *ty != Ty::Bool {
                    return Err(err_one(
                        "tool-condition-type",
                        format!(
                            "`{clause} when` of `tool {}` is a condition, a bool; this is {ty:?}",
                            t.name
                        ),
                        t.span,
                    ));
                }
            }
            let mut commands = Vec::new();
            let mut ui_reads = Vec::new();
            reach(
                root,
                a,
                &mut vec![false; root.actions.len()],
                &mut commands,
                &mut ui_reads,
            );
            if t.from_expose {
                if let Some((sym, span)) = ui_reads.first() {
                    return Err(err_one(
                        "tool-ui-choreography",
                        format!(
                            "exposed action `{}` reads ephemeral UI state `{sym}`: per LLP 1213 §2.3, `expose(...)` is admitted only on state/data actions free of viewport/measurement UI state",
                            t.name
                        ),
                        *span,
                    ));
                }
            }
            for (name, span) in commands {
                if t.from_expose && SKIPPED.contains(&name.as_str()) {
                    return Err(err_one(
                        "tool-ui-choreography",
                        format!(
                            "exposed action `{}` invokes UI choreography command `{name}`: per LLP 1213 §2.3, `expose(...)` is admitted only on state/data actions free of ephemeral UI choreography (split focus/scroll/modal side effects into a separate UI action)",
                            t.name
                        ),
                        span,
                    ));
                }
                if SKIPPED.contains(&name.as_str()) || RUN.contains(&name.as_str()) {
                    let pure = matches!(name.as_str(), "preventDefault" | "stopPropagation");
                    if t.consequence == Consequence::Reads && RUN.contains(&name.as_str()) && !pure
                    {
                        return Err(err_one(
                            "tool-reads-command",
                            format!(
                                "`tool {}` says it `reads`, and its action reaches `{name}`, which acts: say `writes`",
                                t.name
                            ),
                            span,
                        ));
                    }
                    continue;
                }
                if t.from_expose
                    && matches!(
                        name.as_str(),
                        "showModal" | "showPopover" | "hidePopover" | "togglePopover"
                    )
                {
                    return Err(err_one(
                        "tool-ui-choreography",
                        format!(
                            "exposed action `{}` invokes UI choreography command `{name}`: per LLP 1213 §2.3, `expose(...)` refuses dialog/popover UI choreography",
                            t.name
                        ),
                        span,
                    ));
                }
                return Err(err_one(
                    "tool-command",
                    format!(
                        "`tool {}` reaches `{name}`, which acts in the person's name, waits for them or reaches outside the app, and a caller is not the person (LLP 1111 D4a): write the tool's own action without it",
                        t.name
                    ),
                    span,
                ));
            }
            let at = |d: Option<usize>| d.map(|i| self.derives[i]);
            let (returns, fails, available) = (
                at(derive("returns")),
                at(derive("fails")),
                at(derive("available")),
            );
            self.b.tool(
                &t.name,
                t.consequence.word(),
                [t.additive, t.idempotent, t.closed],
                &t.description,
                self.actions[a],
                [returns, fails, available],
            );
        }
        Ok(())
    }
}

/// The commands action `a`'s reach names (module doc), each with its span,
/// plus any ephemeral UI state reads (`exactViewport` resources or `measure(...)`).
fn reach(
    root: &Component,
    a: usize,
    seen: &mut Vec<bool>,
    out: &mut Vec<(String, Span)>,
    ui_reads: &mut Vec<(String, Span)>,
) {
    if std::mem::replace(&mut seen[a], true) {
        return;
    }
    let mut next = Vec::new();
    walk(root, &root.actions[a].body, &mut next, out, ui_reads);
    for b in next {
        reach(root, b, seen, out, ui_reads);
    }
}

fn walk(
    root: &Component,
    body: &[Stmt],
    next: &mut Vec<usize>,
    out: &mut Vec<(String, Span)>,
    ui_reads: &mut Vec<(String, Span)>,
) {
    let action = |name: &str| root.actions.iter().position(|x| x.name == name);
    for s in body {
        match s {
            Stmt::Command {
                name, args, span, ..
            } => {
                out.push((name.clone(), *span));
                for arg in args {
                    scan_ephemeral_ui(root, arg, ui_reads);
                }
            }
            Stmt::Send { target, args, .. } => {
                for arg in args {
                    scan_ephemeral_ui(root, arg, ui_reads);
                }
                let then = (root.mutations.iter().find(|m| &m.name == target))
                    .and_then(|m| m.then.as_ref())
                    .and_then(|(name, _)| action(name));
                next.extend(then);
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                scan_ephemeral_ui(root, cond, ui_reads);
                walk(root, then, next, out, ui_reads);
                walk(root, otherwise, next, out, ui_reads);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                scan_ephemeral_ui(root, subject, ui_reads);
                walk(root, &some.1, next, out, ui_reads);
                walk(root, none, next, out, ui_reads);
            }
            Stmt::Call {
                action: name,
                args,
                body,
                ..
            } => {
                for arg in args {
                    scan_ephemeral_ui(root, arg, ui_reads);
                }
                next.extend(action(name));
                walk(root, body, next, out, ui_reads);
            }
            Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } => {
                scan_ephemeral_ui(root, expr, ui_reads);
            }
            Stmt::Refresh { .. } => {}
        }
    }
}

fn scan_ephemeral_ui(root: &Component, expr: &Expr, out: &mut Vec<(String, Span)>) {
    match expr {
        Expr::Ident(name, span) => {
            if name == "exactViewport"
                || root
                    .resources
                    .iter()
                    .any(|r| r.name == *name && r.source == "exactViewport")
            {
                out.push((name.clone(), *span));
            }
        }
        Expr::Call(name, args, span) => {
            if name == "measure" || name == "exactViewport" {
                out.push((name.clone(), *span));
            }
            for arg in args {
                scan_ephemeral_ui(root, arg, out);
            }
        }
        Expr::Member(inner, _, _)
        | Expr::Some(inner, _)
        | Expr::Unary(_, inner, _)
        | Expr::NamedArg(_, inner, _)
        | Expr::ParseId { expr: inner, .. }
        | Expr::Arrow { body: inner, .. }
        | Expr::Typed(inner, _, _) => scan_ephemeral_ui(root, inner, out),
        Expr::Binary(_, a, b, _) => {
            scan_ephemeral_ui(root, a, out);
            scan_ephemeral_ui(root, b, out);
        }
        Expr::Ternary(c, a, b, _) => {
            scan_ephemeral_ui(root, c, out);
            scan_ephemeral_ui(root, a, out);
            scan_ephemeral_ui(root, b, out);
        }
        Expr::Match {
            subject,
            some,
            none,
            ..
        } => {
            scan_ephemeral_ui(root, subject, out);
            scan_ephemeral_ui(root, some, out);
            scan_ephemeral_ui(root, none, out);
        }
        Expr::EnumMatch { subject, arms, .. } => {
            scan_ephemeral_ui(root, subject, out);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    scan_ephemeral_ui(root, g, out);
                }
                scan_ephemeral_ui(root, &arm.body, out);
            }
        }
        Expr::EnumVariant { args, .. } | Expr::List(args, _) => {
            for arg in args {
                scan_ephemeral_ui(root, arg, out);
            }
        }
        Expr::Let { value, body, .. } => {
            scan_ephemeral_ui(root, value, out);
            scan_ephemeral_ui(root, body, out);
        }
        Expr::Template(parts, _) => {
            for part in parts {
                if let TemplatePart::Expr(e) = part {
                    scan_ephemeral_ui(root, e, out);
                }
            }
        }
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(..) => {}
    }
}
