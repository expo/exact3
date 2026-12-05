//! `DEVICE_FACTS` (`exactViewport`, `exactPage`) hoisting pass (LLP 1210.002 D1).
//!
//! Extracted from `contract/syntax/src/inline.rs` into a dedicated lowering pass so
//! compiled-once `component_defs` can reference hoisted device-fact resources directly
//! without AST inlining.

use contract_syntax::{File, ResourceDecl};

/// The sources a child component may read itself: device facts that hold no app data
/// and open no network request, shared across every instance of that component.
pub const DEVICE_FACTS: &[&str] = &["exactViewport", "exactPage"];

/// Whether `r` declares a hoistable device-fact read.
pub fn reads_device(r: &ResourceDecl) -> bool {
    DEVICE_FACTS.contains(&r.source.as_str())
        && r.args.is_empty()
        && r.placeholder.is_none()
        && r.each.is_none()
}

/// The root resource name for child `component`'s device-fact declaration `name`.
/// `@` cannot appear in an authored identifier.
pub fn hoisted_name(component: &str, name: &str) -> String {
    format!("{name}@{component}")
}

/// Collect every child component's hoistable device-fact resources in declaration order.
pub fn hoist_from_file(file: &File) -> Vec<ResourceDecl> {
    let mut out = Vec::new();
    for c in file.components.iter().skip(1) {
        for r in c.resources.iter().filter(|r| reads_device(r)) {
            out.push(ResourceDecl {
                name: hoisted_name(&c.name, &r.name),
                ..r.clone()
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hoists_device_facts_from_child_components_only() {
        let src = r#"shape Viewport
  width: number
shape Page
  title: string
component App
  resource vp = exactViewport() as shape Viewport
  view
    Child()
component Child
  resource cvp = exactViewport() as shape Viewport
  resource page = exactPage() as shape Page
  view
    text `${cvp.width}`
"#;
        let file = contract_syntax::parse(src).expect("parse");
        let hoisted = hoist_from_file(&file);
        assert_eq!(hoisted.len(), 2);
        assert_eq!(hoisted[0].name, "cvp@Child");
        assert_eq!(hoisted[1].name, "page@Child");
    }
}
