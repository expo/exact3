//! The evaluator's steps a product may hold: those the bodies of its plan use, and no
//! other. The plan's every body is read for its instructions, and the names are the
//! evaluator's own two tables of steps, an opcode's and a standard call's, so no step is
//! outside the comparison: a function's, a callback's (`map`, `filter`) or any other
//! instruction's.
use exact_plan::{Opcode, Plan, Stdlib};
use std::collections::BTreeSet;

/// One step the evaluator exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Step {
    /// The table that selects it: `calls` for a standard function's, `op` for an opcode's.
    pub table: &'static str,
    pub name: &'static str,
}

impl Step {
    /// The modules a step of this table is defined in, as a symbol's path names them.
    pub fn modules(&self) -> &'static [&'static str] {
        match self.table {
            "calls" => &["calls"],
            _ => &["op", "callback", "expressions"],
        }
    }
}

/// The rows `id => step` of one of the evaluator's selection tables.
fn rows(source: &'static str, opening: &str) -> Vec<(&'static str, &'static str)> {
    let table = source.split(opening).nth(1);
    let table = table.and_then(|t| t.split("\n}").next()).unwrap();
    let row = |pair: &'static str| {
        let (id, step) = pair.split_once("=>")?;
        Some((id.trim(), step.trim()))
    };
    table.split(',').filter_map(row).collect()
}

/// Each instruction the evaluator has a step for, as a refusal names it, with its step:
/// a roster function by its name, an opcode by its own.
fn selections() -> Vec<(String, Step)> {
    let calls = rows(
        include_str!("../../../../core-eval/src/calls.rs"),
        "\nroster! {",
    );
    let ops = rows(
        include_str!("../../../../core-eval/src/lib.rs"),
        "\nhandlers! {",
    );
    let mut out = Vec::new();
    for f in Stdlib::ALL {
        let Some((_, name)) = calls.iter().find(|(id, _)| format!("{f:?}") == *id) else {
            assert!(exact_core_eval::calls::handler(f).is_none(), "{f:?}");
            continue;
        };
        let table = "calls";
        out.push((format!("`{}`", f.name()), Step { table, name }));
    }
    assert_eq!(out.len(), calls.len(), "a function's step was not read");
    for op in Opcode::ALL {
        let Some((_, name)) = ops.iter().find(|(id, _)| format!("{op:?}") == *id) else {
            assert!(exact_core_eval::handler(op).is_none(), "{op:?}");
            continue;
        };
        let table = "op";
        out.push((format!("opcode `{op:?}`"), Step { table, name }));
    }
    assert_eq!(
        out.len(),
        calls.len() + ops.len(),
        "an opcode's step was not read"
    );
    out
}

/// Every step the evaluator exports, each once, with the first instruction that runs it.
pub fn steps() -> Vec<(String, Step)> {
    let mut seen = BTreeSet::new();
    let mut steps = selections();
    steps.retain(|(_, step)| seen.insert(*step));
    steps
}

/// The steps the bodies of a plan use: each instruction's, a call's by its function. A plan
/// that needs no session links no evaluator, and no step reads its literals: it uses none.
pub fn used(plan: &Plan) -> BTreeSet<Step> {
    let admission = exact_core_link::admit(plan).unwrap();
    if !exact_core_plan::needs_session(plan, &admission.used) {
        return BTreeSet::new();
    }
    let selections = selections();
    let step = |runs: String| selections.iter().find(|(r, _)| *r == runs).map(|(_, s)| *s);
    let mut used = BTreeSet::new();
    plan.each_code(&mut |row| {
        let mut r = exact_plan::bytes::Reader::new(plan.code(row));
        while !r.is_empty() {
            let (op, args) = exact_core_eval::instruction(&mut r).unwrap();
            let runs = match op {
                Opcode::Call => format!("`{}`", Stdlib::ALL[args[0] as usize].name()),
                op => format!("opcode `{op:?}`"),
            };
            used.insert(step(runs.clone()).unwrap_or_else(|| panic!("no step runs {runs}")));
        }
    });
    used
}

/// Every step a product holds that no body of its plan uses, and every used one it lacks.
pub fn refusals(name: &str, plan: &Plan, held: impl Fn(&Step) -> bool) -> Vec<String> {
    let used = used(plan);
    let mut out = Vec::new();
    for (runs, step) in steps() {
        let verb = if step.table == "calls" { "call" } else { "use" };
        match (held(&step), used.contains(&step)) {
            (true, false) => out.push(format!(
                "{name} holds the step of {runs}, which its plan does not {verb}"
            )),
            (false, true) => out.push(format!(
                "{name} lacks the step of {runs}, which its plan {verb}s"
            )),
            _ => {}
        }
    }
    out
}
