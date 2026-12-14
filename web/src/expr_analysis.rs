use super::{lower_checked, Entry, Scope};
use crate::plan::Plan;
use exact_plan::{Code, Opcode, Value};
use std::collections::BTreeSet;

pub(crate) fn capture_thunk(plan: &Plan, derive: &exact_plan::DerivesRow) -> bool {
    derive.unsettled
        && crate::active::numeric(plan, derive.ty)
        && plan.str(derive.name).starts_with("@argument:")
}

/// Each region is a frame, including branches that bind no row index.
pub(crate) fn indexed(plan: &Plan) -> bool {
    *plan.facts.indexed.get_or_init(|| indexed_fact(plan))
}
fn indexed_fact(plan: &Plan) -> bool {
    crate::active::walk(
        plan,
        plan.bindings
            .iter()
            .map(|b| b.expr)
            .chain(plan.regions.iter().flat_map(|r| [r.subject, r.key]))
            .chain(
                plan.handlers
                    .iter()
                    .flat_map(|h| h.args.iter().map(move |a| plan.arg(a).expr)),
            )
            .chain(plan.handlers.iter().map(|h| plan.action(h.action).body))
            .collect(),
    )
    .iter()
    .any(|i| i.op == Opcode::LoadIndex)
}

pub(super) struct Navigation<'a> {
    pub(super) carried: u32,
    pub(super) hints: &'a mut BTreeSet<String>,
    pub(super) forwards: Option<bool>,
}

pub(crate) fn navigation_hints(
    plan: &Plan,
    code: Code,
    carried: u32,
    hints: &mut BTreeSet<String>,
) -> bool {
    let scope = Scope {
        alternatives: true,
        ..Scope::default()
    };
    let mut navigation = Navigation {
        carried,
        hints,
        forwards: None,
    };
    let mut errors = Vec::new();
    let result = lower_checked(
        plan,
        code,
        &scope,
        Some(&mut errors),
        &mut false,
        Some(&mut navigation),
    );
    result.is_ok() && errors.is_empty() && navigation.forwards == Some(true)
}

pub(super) fn hint_values(entry: &Entry, hints: &mut BTreeSet<String>) {
    if let Some((_, yes, no)) = entry.choice.as_deref() {
        hint_values(yes, hints);
        hint_values(no, hints);
    } else if let Some(address) = entry.value.as_ref().and_then(Value::as_str) {
        hints.insert(address.into());
    }
}

// Function arguments and lexical values are strict, kept values. A use inside
// a callback is repeated even when it occurs only once in the bytecode.
pub(super) fn reused(ops: &[exact_plan::bytecode::Instruction], id: usize) -> bool {
    let (mut depth, mut reads) = (0, 0);
    let mut callbacks = Vec::new();
    for i in ops {
        callbacks.retain(|end| *end > i.pc);
        match i.op {
            Opcode::BindLocal => depth += 1,
            Opcode::DropLocal if depth == 0 => break,
            Opcode::DropLocal => depth -= 1,
            Opcode::Map | Opcode::Filter => callbacks.push(i.args[0] as usize),
            Opcode::LoadLocal if i.args[0] as usize == id => {
                reads += 1;
                if reads > 1 || !callbacks.is_empty() {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

pub(crate) fn constant(plan: &Plan, code: Code, scope: &Scope) -> Option<Value> {
    let mut scope = scope.clone();
    scope.alternatives = true;
    scope.finite_items = true;
    let lowered = lower_checked(plan, code, &scope, None, &mut false, None).ok()?;
    lowered.value
}

pub(crate) fn id_text(plan: &Plan, code: Code, scope: &Scope) -> Option<super::IdText> {
    let mut scope = scope.clone();
    scope.alternatives = true;
    scope.prove_id_text = true;
    scope.string_choices = false;
    scope.finite_items = false;
    lower_checked(plan, code, &scope, None, &mut false, None)
        .ok()?
        .id_text()
}
