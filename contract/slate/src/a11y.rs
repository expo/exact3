//! Compositional `ComponentA11ySummary` analysis over HIR (`LLP 1226.000` D6, `LLP 1228.003` D2).
//!
//! Runs once per component in reverse-topological DAG order (`O(sum |component|)`),
//! producing identical mandatory accessibility refusals on `exact check` and `exact build`
//! without flattening component trees!

use crate::cst::{Expr, SlateDiag, ViewNode};
use contract_hir_api::{ComponentA11ySummary, OutletA11yContract};
use std::collections::BTreeMap;

/// Interactive HTML/Contract tags that require an accessible name and may not nest.
pub fn is_interactive_tag(tag: &str) -> bool {
    matches!(tag, "button" | "input" | "link" | "select" | "textarea")
}

#[derive(Clone, Copy, Default)]
struct AncestorCtx {
    inside_interactive: bool,
    inside_a11y_merge: bool,
    rejects_each: bool,
    contributes_label: bool,
}

/// Compute one component's [`ComponentA11ySummary`] given summaries of its callee components
/// and local fragments, emitting mandatory accessibility diagnostics directly into `diags`.
pub fn check_component_a11y(
    comp_name: &str,
    view: &[ViewNode],
    callee_summaries: &BTreeMap<String, ComponentA11ySummary>,
    fragment_summaries: &BTreeMap<String, ComponentA11ySummary>,
    diags: &mut Vec<SlateDiag>,
) -> ComponentA11ySummary {
    let mut summary = ComponentA11ySummary::default();
    walk_nodes(
        comp_name,
        view,
        AncestorCtx::default(),
        callee_summaries,
        fragment_summaries,
        &mut summary,
        diags,
    );
    summary
}

/// Compute a fragment's compositional a11y summary in definition scope.
pub fn summarize_fragment(
    view: &[ViewNode],
    callee_summaries: &BTreeMap<String, ComponentA11ySummary>,
    fragment_summaries: &BTreeMap<String, ComponentA11ySummary>,
) -> ComponentA11ySummary {
    let mut summary = ComponentA11ySummary::default();
    let mut ignored = Vec::new();
    walk_nodes(
        "<fragment>",
        view,
        AncestorCtx::default(),
        callee_summaries,
        fragment_summaries,
        &mut summary,
        &mut ignored,
    );
    summary
}

fn walk_nodes(
    comp_name: &str,
    nodes: &[ViewNode],
    ctx: AncestorCtx,
    callees: &BTreeMap<String, ComponentA11ySummary>,
    fragments: &BTreeMap<String, ComponentA11ySummary>,
    summary: &mut ComponentA11ySummary,
    diags: &mut Vec<SlateDiag>,
) -> (bool, bool, bool) {
    // Returns (contains_interactive, contains_each, has_label) for this subtree.
    let mut has_inter = false;
    let mut has_each = false;
    let mut has_label = false;

    for node in nodes {
        match node {
            ViewNode::Element {
                tag,
                attrs,
                inline_content,
                children,
                span,
                ..
            } => {
                let interactive = is_interactive_tag(tag);
                let a11y_merge = attrs
                    .iter()
                    .any(|a| a.name == "a11y-merge" && matches!(a.value, Expr::Bool(true, _)));
                let explicit_label = attrs
                    .iter()
                    .any(|a| matches!(a.name.as_str(), "aria-label" | "placeholder" | "title"));
                if interactive && ctx.inside_interactive {
                    diags.push(SlateDiag::new(
                        "A001",
                        format!(
                            "nested interactive control `<{tag}>` inside another interactive control in `{comp_name}`"
                        ),
                        *span,
                    ));
                }
                if a11y_merge && explicit_label {
                    diags.push(SlateDiag::new(
                        "A002",
                        format!(
                            "`a11y-merge=true` cannot coexist with explicit `aria-label` on `<{tag}>` in `{comp_name}`"
                        ),
                        *span,
                    ));
                }

                let child_ctx = AncestorCtx {
                    inside_interactive: ctx.inside_interactive || interactive,
                    inside_a11y_merge: ctx.inside_a11y_merge || a11y_merge,
                    rejects_each: ctx.rejects_each || a11y_merge,
                    contributes_label: ctx.contributes_label || interactive || a11y_merge,
                };
                let (c_inter, c_each, c_label) = walk_nodes(
                    comp_name, children, child_ctx, callees, fragments, summary, diags,
                );
                let own_text = tag == "text"
                    || inline_content.is_some()
                    || attrs.iter().any(|a| a.name == "text");
                let node_has_label = explicit_label || own_text || c_label;

                if interactive && !node_has_label {
                    diags.push(SlateDiag::new(
                        "A003",
                        format!(
                            "interactive control `<{tag}>` in `{comp_name}` requires a statically derivable accessible name"
                        ),
                        *span,
                    ));
                }
                if a11y_merge && c_each {
                    diags.push(SlateDiag::new(
                        "A004",
                        format!(
                            "`a11y-merge=true` on `<{tag}>` in `{comp_name}` refuses dynamic `for` children"
                        ),
                        *span,
                    ));
                }
                has_inter |= interactive || c_inter;
                has_each |= c_each;
                has_label |= node_has_label;
            }
            ViewNode::ComponentUse {
                name,
                children,
                span,
                ..
            } => {
                let callee = callees
                    .get(name)
                    .or_else(|| fragments.get(name))
                    .cloned()
                    .unwrap_or_default();

                if ctx.inside_interactive && callee.own_contains_interactive {
                    diags.push(SlateDiag::new(
                        "A001",
                        format!(
                            "component `{name}` contains an interactive control and cannot mount inside an interactive ancestor in `{comp_name}`"
                        ),
                        *span,
                    ));
                }
                if ctx.rejects_each && callee.own_contains_each {
                    diags.push(SlateDiag::new(
                        "A004",
                        format!(
                            "component `{name}` contains a `for` loop and cannot mount under `a11y-merge=true` in `{comp_name}`"
                        ),
                        *span,
                    ));
                }

                // Check projected `SlotFill` children against callee's per-outlet contracts
                // AND caller's enclosing ancestor context!
                let mut fill_label = false;
                let mut fill_inter = false;
                let mut fill_each = false;
                for (ord, child) in children.iter().enumerate() {
                    let outlet_contract = callee
                        .outlets
                        .get(&(ord as u16))
                        .or_else(|| callee.outlets.get(&0))
                        .copied()
                        .unwrap_or_default();
                    let fill_ctx = AncestorCtx {
                        inside_interactive: ctx.inside_interactive
                            || outlet_contract.inside_interactive,
                        inside_a11y_merge: ctx.inside_a11y_merge
                            || outlet_contract.inside_a11y_merge,
                        rejects_each: ctx.rejects_each || outlet_contract.rejects_each,
                        contributes_label: ctx.contributes_label
                            || outlet_contract.contributes_label,
                    };
                    let body = match child {
                        ViewNode::SlotFill { body, .. } => body.as_slice(),
                        other => std::slice::from_ref(other),
                    };
                    let (fi, fe, fl) = walk_nodes(
                        comp_name, body, fill_ctx, callees, fragments, summary, diags,
                    );
                    fill_inter |= fi;
                    fill_each |= fe;
                    if outlet_contract.contributes_label || ctx.contributes_label {
                        fill_label |= fl;
                    }
                }
                has_inter |= callee.own_contains_interactive || fill_inter;
                has_each |= callee.own_contains_each || fill_each;
                has_label |= callee.own_has_label || fill_label;
            }
            ViewNode::For {
                body, empty, span, ..
            } => {
                if ctx.rejects_each {
                    diags.push(SlateDiag::new(
                        "A004",
                        format!(
                            "`for` loop is forbidden inside `a11y-merge=true` container in `{comp_name}`"
                        ),
                        *span,
                    ));
                }
                let (bi, _, bl) =
                    walk_nodes(comp_name, body, ctx, callees, fragments, summary, diags);
                let (ei, _, el) =
                    walk_nodes(comp_name, empty, ctx, callees, fragments, summary, diags);
                has_inter |= bi || ei;
                has_each = true;
                has_label |= bl || el;
            }
            ViewNode::If {
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                let (ti, te, tl) = walk_nodes(
                    comp_name,
                    then_children,
                    ctx,
                    callees,
                    fragments,
                    summary,
                    diags,
                );
                has_inter |= ti;
                has_each |= te;
                has_label |= tl;
                for (_, branch) in elif_branches {
                    let (bi, be, bl) =
                        walk_nodes(comp_name, branch, ctx, callees, fragments, summary, diags);
                    has_inter |= bi;
                    has_each |= be;
                    has_label |= bl;
                }
                let (ei, ee, el) = walk_nodes(
                    comp_name,
                    else_children,
                    ctx,
                    callees,
                    fragments,
                    summary,
                    diags,
                );
                has_inter |= ei;
                has_each |= ee;
                has_label |= el;
            }
            ViewNode::IfLet {
                then_children,
                else_children,
                ..
            } => {
                let (ti, te, tl) = walk_nodes(
                    comp_name,
                    then_children,
                    ctx,
                    callees,
                    fragments,
                    summary,
                    diags,
                );
                let (ei, ee, el) = walk_nodes(
                    comp_name,
                    else_children,
                    ctx,
                    callees,
                    fragments,
                    summary,
                    diags,
                );
                has_inter |= ti || ei;
                has_each |= te || ee;
                has_label |= tl || el;
            }
            ViewNode::Match { arms, .. } => {
                for (_, body) in arms {
                    let (ai, ae, al) =
                        walk_nodes(comp_name, body, ctx, callees, fragments, summary, diags);
                    has_inter |= ai;
                    has_each |= ae;
                    has_label |= al;
                }
            }
            ViewNode::Chrome { body, .. } | ViewNode::WithStyle { body, .. } => {
                let (bi, be, bl) =
                    walk_nodes(comp_name, body, ctx, callees, fragments, summary, diags);
                has_inter |= bi;
                has_each |= be;
                has_label |= bl;
            }
            ViewNode::SlotOutlet { fallback, .. } => {
                let ord = summary.outlets.len() as u16;
                summary.outlets.insert(
                    ord,
                    OutletA11yContract {
                        inside_interactive: ctx.inside_interactive,
                        inside_a11y_merge: ctx.inside_a11y_merge,
                        rejects_each: ctx.rejects_each,
                        contributes_label: ctx.contributes_label,
                    },
                );
                let (fi, fe, fl) =
                    walk_nodes(comp_name, fallback, ctx, callees, fragments, summary, diags);
                has_inter |= fi;
                has_each |= fe;
                has_label |= fl || ctx.contributes_label;
            }
            ViewNode::SlotFill { body, .. } => {
                let (fi, fe, fl) =
                    walk_nodes(comp_name, body, ctx, callees, fragments, summary, diags);
                has_inter |= fi;
                has_each |= fe;
                has_label |= fl;
            }
            ViewNode::Let { .. } | ViewNode::Hole(_) => {}
        }
    }

    summary.own_contains_interactive |= has_inter;
    summary.own_contains_each |= has_each;
    summary.own_has_label |= has_label;
    (has_inter, has_each, has_label)
}
