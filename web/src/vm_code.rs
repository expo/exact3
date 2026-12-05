//! Plan bytecode decoding and pure `exact_plan::Value` helpers built on
//! `exact_core_eval` and `exact_plan` (decoupled from `exact_runner`; LLP 1210.004 D4).

use exact_core_eval::Trap;
use exact_plan::{bytes::Reader, Opcode, Plan, Value};

/// List step budget shared with `exact_core_eval`.
pub(crate) const MAX_LIST_STEPS: u32 = 65_536;

/// String byte ceiling shared with `exact_plan`.
pub(crate) const MAX_STRING: usize = exact_plan::strings::MAX_STRING;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Instruction {
    pub pc: usize,
    pub op: Opcode,
    pub args: [u64; 3],
    pub number: f64,
}

pub(crate) fn instructions(code: &[u8]) -> impl Iterator<Item = Result<Instruction, Trap>> + '_ {
    let mut r = Reader::new(code);
    let mut failed = false;
    std::iter::from_fn(move || {
        if failed || r.is_empty() {
            return None;
        }
        let pc = r.position();
        let next = exact_core_eval::instruction(&mut r).map(|(op, raw)| {
            let number = if op == Opcode::Number {
                f64::from_bits(raw[0])
            } else {
                0.0
            };
            let args = if op == Opcode::Number { [0; 3] } else { raw };
            Instruction {
                pc,
                op,
                args,
                number,
            }
        });
        failed = next.is_err();
        Some(next)
    })
}

pub(crate) fn transitive_instructions<'a>(
    plan: &'a Plan,
    code: &'a [u8],
) -> impl Iterator<Item = Result<Instruction, Trap>> + 'a {
    let mut bodies = vec![code];
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    while let Some(body) = bodies.pop() {
        for i in instructions(body) {
            if let Ok(i) = &i {
                if i.op == Opcode::LoadDerive {
                    if let Some(row) = plan.unsettled_body(i.args[0] as u32) {
                        if seen.insert(i.args[0]) {
                            bodies.push(plan.code(row.body));
                        }
                    }
                }
            }
            out.push(i);
        }
    }
    out.into_iter()
}

pub(crate) fn is_literal(plan: &Plan, code: &[u8]) -> bool {
    transitive_instructions(plan, code).all(|i| {
        i.is_ok_and(|i| {
            matches!(
                i.op,
                Opcode::Number
                    | Opcode::Bool
                    | Opcode::Str
                    | Opcode::None
                    | Opcode::Unit
                    | Opcode::Some
                    | Opcode::Return
            ) || i.op == Opcode::LoadDerive && plan.unsettled_body(i.args[0] as u32).is_some()
        })
    })
}

pub(crate) fn value_json(value: &Value, out: &mut String) {
    match value {
        Value::Number(n) if n.is_finite() => {
            exact_num::push_text!(out, "{}", exact_num::Shortest(*n))
        }
        Value::Number(_) | Value::Unit | Value::Option(None) => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Option(Some(v)) => value_json(v, out),
        Value::List(items) | Value::Record(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                value_json(item, out);
            }
            out.push(']');
        }
        other => {
            if let Some(text) = other.as_str() {
                out.push_str(&serde_json::to_string(text).unwrap());
            } else {
                out.push_str("null");
            }
        }
    }
}
