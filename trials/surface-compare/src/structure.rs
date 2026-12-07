//! The grader's reading of a program's shape, for a task whose behaviour a
//! copy can fake: `effects.json`'s `structure` names the reuse it requires,
//! and the check reads the syntax tree both surfaces lower to, so a
//! component's name is the author's to choose.
//!
//! `{"uses": 3, "holds": ["-less", "-more"], "wraps": "summary"}`: one
//! component is used at least `uses` times and its own view holds a
//! `testId` ending in each of `holds`; one component with a slot is used
//! with children that hold the element whose `testId` is `wraps`.

use crate::grade::{Failure, Task};
use contract_syntax::{BinOp, Expr, File, Node, TemplatePart};

/// The test name structural failures carry.
pub const TEST: &str = "the program's structure";

/// Each structural requirement of `task` that `file` does not meet.
pub fn check(file: &File, task: &Task) -> Vec<Failure> {
    let want = &task.effects["structure"];
    if !want.is_object() {
        return Vec::new();
    }
    let failure = |reason: String| Failure { test: TEST.into(), line: 0, reason };
    let mut out = Vec::new();
    let uses = want["uses"].as_u64().unwrap_or(0) as usize;
    let holds: Vec<&str> =
        (want["holds"].as_array().into_iter().flatten()).filter_map(|h| h.as_str()).collect();
    if uses > 0 {
        let reused = file.components.iter().any(|c| {
            let ids = test_ids(&c.view);
            used(file, &c.name).len() >= uses
                && holds.iter().all(|h| ids.iter().any(|id| id.ends_with(h)))
        });
        if !reused {
            out.push(failure(format!(
                "no one component holds the testIds ending {holds:?} and is used {uses} times: write it once and use it {uses} times"
            )));
        }
    }
    if let Some(wraps) = want["wraps"].as_str() {
        let wrapped =
            (file.components.iter()).filter(|c| c.slot && holds_children(&c.view)).any(|c| {
                used(file, &c.name)
                    .iter()
                    .any(|children| test_ids(children).iter().any(|id| id == wraps))
            });
        if !wrapped {
            out.push(failure(format!(
                "no component with a slot is used around `{wraps}`: write the wrapper once and put `{wraps}` in it as its children"
            )));
        }
    }
    out
}

/// The children of each use of the component `name`, in every view.
fn used<'a>(file: &'a File, name: &str) -> Vec<&'a [Node]> {
    let mut out = Vec::new();
    for c in &file.components {
        for n in Node::walk(&c.view) {
            if let Node::Use { name: used, children, .. } = n {
                if used == name {
                    out.push(children.as_slice());
                }
            }
        }
    }
    out
}

/// Whether `view` places its slot's children.
fn holds_children(view: &[Node]) -> bool {
    Node::walk(view).any(|n| matches!(n, Node::Children { .. }))
}

/// Each `testId` written in `view`, its literal text: a template's or a
/// concatenation's text parts, each expression in it as `*`.
fn test_ids(view: &[Node]) -> Vec<String> {
    let mut out = Vec::new();
    for n in Node::walk(view) {
        if let Node::Element { attrs, .. } = n {
            out.extend(attrs.iter().filter(|a| a.name == "testId").map(|a| literal(&a.value)));
        }
    }
    out
}

fn literal(e: &Expr) -> String {
    match e {
        Expr::Str(s, _) => s.clone(),
        Expr::Template(parts, _) => (parts.iter())
            .map(|p| match p {
                TemplatePart::Text(t) => t.clone(),
                TemplatePart::Expr(e) => literal(e),
            })
            .collect(),
        Expr::Binary(BinOp::Add, a, b, _) => literal(a) + &literal(b),
        _ => "*".into(),
    }
}
