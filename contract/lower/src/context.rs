//! `provide`/`inject` lexical context resolution pass (LLP 1210.002 D1, LLP 1035.005.000 D9).
//!
//! Extracted from `contract/syntax/src/inline.rs` into a dedicated pass in `contract/lower/`
//! so compiled-once `component_defs` resolve injected bindings statically from the nearest
//! enclosing `provide` section without requiring AST inlining.

use crate::LowerError;
use contract_syntax::{Binding, Component, Expr, File, Node, Span};
use std::collections::BTreeMap;

/// A statically resolved `inject` binding at one component use site.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInject {
    /// Component name whose `provide` section supplied this binding.
    pub provider_component: String,
    /// Provided expression, in `provider_component`'s lexical scope.
    pub expr: Expr,
    /// Source span of the `provide` binding.
    pub span: Span,
}

/// Lexical `provide`/`inject` resolution map for every reachable component use.
/// Keyed by `(target_component_name, use_span)` -> `(inject_name -> ResolvedInject)`.
#[derive(Debug, Clone, Default)]
pub struct ContextMap {
    /// Resolved injects per component use site.
    pub uses: BTreeMap<(String, Span), BTreeMap<String, ResolvedInject>>,
}

impl ContextMap {
    /// Look up the statically resolved provider expression for `inject_name` at `(component, span)`.
    pub fn get(&self, component: &str, span: Span, inject_name: &str) -> Option<&ResolvedInject> {
        self.uses
            .get(&(component.to_string(), span))
            .and_then(|m| m.get(inject_name))
    }
}

#[derive(Clone)]
struct ActiveProvide {
    component: String,
    name: String,
    expr: Expr,
    span: Span,
}

#[derive(Clone)]
struct SlotFill<'a> {
    nodes: &'a [Node],
    provides: Vec<ActiveProvide>,
    outer: Option<Box<SlotFill<'a>>>,
}

/// Resolve all `provide`/`inject` bindings across `file` without AST expansion.
pub fn resolve(file: &File) -> Result<ContextMap, Vec<LowerError>> {
    let Some(root) = file.components.first() else {
        return Ok(ContextMap::default());
    };
    let by_name: BTreeMap<&str, &Component> = file
        .components
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let mut provides: Vec<ActiveProvide> = root
        .provides
        .iter()
        .map(|b| active(&root.name, b))
        .collect();
    let mut map = ContextMap::default();
    let mut errors = Vec::new();
    walk(
        &root.view,
        &by_name,
        &mut provides,
        None,
        0,
        &mut map,
        &mut errors,
    );
    if errors.is_empty() {
        Ok(map)
    } else {
        Err(errors)
    }
}

fn active(component: &str, b: &Binding) -> ActiveProvide {
    ActiveProvide {
        component: component.to_string(),
        name: b.name.clone(),
        expr: b.expr.clone(),
        span: b.span,
    }
}

fn walk<'a>(
    nodes: &'a [Node],
    by_name: &BTreeMap<&'a str, &'a Component>,
    provides: &mut Vec<ActiveProvide>,
    fill: Option<&SlotFill<'a>>,
    depth: u32,
    map: &mut ContextMap,
    errors: &mut Vec<LowerError>,
) {
    if depth >= 32 {
        return;
    }
    for node in nodes {
        match node {
            Node::Use {
                name,
                children,
                span,
                ..
            } => {
                let Some(&target) = by_name.get(name.as_str()) else {
                    continue;
                };
                if !target.injects.is_empty() {
                    let mut resolved = BTreeMap::new();
                    let mut missing = Vec::new();
                    for inject in &target.injects {
                        if let Some(p) = provides.iter().rev().find(|p| p.name == inject.name) {
                            resolved.insert(
                                inject.name.clone(),
                                ResolvedInject {
                                    provider_component: p.component.clone(),
                                    expr: p.expr.clone(),
                                    span: p.span,
                                },
                            );
                        } else {
                            missing.push(inject.name.as_str());
                        }
                    }
                    if !missing.is_empty() {
                        let names = missing
                            .iter()
                            .map(|n| format!("`{n}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        errors.push(LowerError {
                            id: "lower-missing-provide",
                            message: format!(
                                "`{name}` injects {names}, and no component above this use provides it"
                            ),
                            span: *span,
                        });
                    }
                    map.uses.insert((name.clone(), *span), resolved);
                }
                // Slot fills see the caller's provider stack, never the slot component's own.
                let child_fill = target.slot.then(|| SlotFill {
                    nodes: children,
                    provides: provides.clone(),
                    outer: fill.cloned().map(Box::new),
                });
                let outer_len = provides.len();
                for b in &target.provides {
                    provides.push(active(&target.name, b));
                }
                walk(
                    &target.view,
                    by_name,
                    provides,
                    child_fill.as_ref(),
                    depth + 1,
                    map,
                    errors,
                );
                provides.truncate(outer_len);
            }
            Node::Children { .. } => {
                if let Some(fill) = fill {
                    let mut caller_provides = fill.provides.clone();
                    walk(
                        fill.nodes,
                        by_name,
                        &mut caller_provides,
                        fill.outer.as_deref(),
                        depth,
                        map,
                        errors,
                    );
                }
            }
            Node::Element { children, .. } => {
                walk(children, by_name, provides, fill, depth, map, errors);
            }
            Node::When {
                then, otherwise, ..
            } => {
                walk(then, by_name, provides, fill, depth, map, errors);
                walk(otherwise, by_name, provides, fill, depth, map, errors);
            }
            Node::Each { body, .. } => {
                walk(body, by_name, provides, fill, depth, map, errors);
            }
            Node::Match { some, none, .. } => {
                walk(&some.1, by_name, provides, fill, depth, map, errors);
                walk(none, by_name, provides, fill, depth, map, errors);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_provider_wins_and_slot_fills_see_caller_provides() {
        let src = r#"component App
  provide
    tone = "outer"
  view
    column
      Frame()
        Leaf()
      Inner()

component Frame
  slot
  provide
    tone = "frame-private"
  view
    column
      children

component Inner
  provide
    tone = "inner"
  view
    Leaf()

component Leaf
  inject
    tone: string
  view
    text tone
"#;
        let file = contract_syntax::parse(src).expect("parse");
        let ctx = resolve(&file).expect("resolve");
        let leaf_uses: Vec<_> = ctx
            .uses
            .iter()
            .filter(|((name, _), _)| name == "Leaf")
            .collect();
        assert_eq!(leaf_uses.len(), 2);
        let providers: Vec<&str> = leaf_uses
            .iter()
            .map(|(_, m)| m["tone"].provider_component.as_str())
            .collect();
        assert!(
            providers.contains(&"App"),
            "slot fill sees App: {providers:?}"
        );
        assert!(
            providers.contains(&"Inner"),
            "Inner child sees Inner: {providers:?}"
        );
    }

    #[test]
    fn missing_provider_is_refused() {
        let src = r#"component App
  view
    Leaf()
component Leaf
  inject
    theme: string
  view
    text theme
"#;
        let file = contract_syntax::parse(src).expect("parse");
        let errs = resolve(&file).expect_err("missing provider must fail");
        assert_eq!(errs[0].id, "lower-missing-provide");
    }
}
