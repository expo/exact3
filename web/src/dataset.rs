use super::{collect, entry, known, lower_checked, quote, Checked, Entry, Helper};
use crate::plan::Plan;
use exact_plan::bytecode::Instruction;
use exact_plan::{Code, Opcode, Stdlib, Value};
use std::ops::Range;

#[path = "dataset-format.rs"]
mod format;

pub(crate) fn collect_dataset(
    plan: &Plan,
    code: Code,
    scope: &super::Scope,
) -> (String, Vec<String>) {
    if let Some(folded) = constant_dataset(plan, code) {
        return match folded {
            Ok(value) => (value, vec![]),
            Err(why) => (String::new(), vec![why]),
        };
    }
    let mut scope = scope.clone();
    scope.authored_data = Scope::Live;
    collect(plan, code, &scope)
}

/// Lower `Opcode::NativeProps` for an admitted `NodeType::NativeView` into a JS object literal
/// of stringified scalar props (omitting `Option::None`), matching `exact_core_eval::native_props`.
pub(crate) fn collect_native_props(
    plan: &Plan,
    code: Code,
    scope: &super::Scope,
) -> Checked<String> {
    if !dataset_reads_runtime(plan, code) {
        if let Some(value) = crate::bindings::constant_value(plan, code) {
            if let Some(raw) = value.as_str() {
                if let Ok(map) =
                    serde_json::from_str::<std::collections::BTreeMap<String, String>>(raw)
                {
                    let fields = map
                        .into_iter()
                        .map(|(k, v)| format!("{}:{}", quote(&k), quote(&v)))
                        .collect::<Vec<_>>()
                        .join(",");
                    return Ok(format!("({{{fields}}})"));
                }
            }
        }
    }
    let mut scope = scope.clone();
    scope.authored_data = Scope::NativeView;
    let (js, errors) = collect(plan, code, &scope);
    if let Some(first) = errors.into_iter().next() {
        return Err(first);
    }
    Ok(js)
}

pub(crate) fn guarded_dataset_resources(plan: &Plan) -> bool {
    !plan.resources.is_empty()
        && plan.router.is_none()
        && plan.view_bindings().any(|binding| {
            crate::projection::props::dataset(&binding) && dataset_reads_runtime(plan, binding.expr)
        })
}

fn dataset_reads_runtime(plan: &Plan, code: Code) -> bool {
    crate::active::walk(plan, vec![code])
        .iter()
        .any(|i| match i.op {
            Opcode::LoadSlot
            | Opcode::LoadItem
            | Opcode::LoadIndex
            | Opcode::LoadBound
            | Opcode::LoadParam
            | Opcode::LoadResource
            | Opcode::PendingResource
            | Opcode::CurrentResource
            | Opcode::HasMoreResource
            | Opcode::CappedResource
            | Opcode::PendingMoreResource
            | Opcode::FailedMoreResource
            | Opcode::FailureMoreResource
            | Opcode::FailedResource
            | Opcode::FailureResource
            | Opcode::PendingMutation
            | Opcode::FailedMutation
            | Opcode::FailureMutation => true,
            Opcode::Call => matches!(
                Stdlib::from_wire(i.args[0] as u8),
                Some(
                    Stdlib::PerformanceNow
                        | Stdlib::Frame
                        | Stdlib::RangeFrame
                        | Stdlib::Measure
                        | Stdlib::ElementFromPoint
                        | Stdlib::ElementsFromPoint
                        | Stdlib::QuerySelectorAll
                        | Stdlib::SharedFiles
                )
            ),
            _ => false,
        })
}

fn constant_dataset(plan: &Plan, code: Code) -> Option<Checked<String>> {
    if dataset_reads_runtime(plan, code) {
        return None;
    }
    let value = crate::bindings::constant_value(plan, code)?;
    let fields =
        serde_json::from_str::<std::collections::BTreeMap<String, String>>(value.as_str()?).ok()?;
    let values = fields.into_iter().flat_map(|(word, value)| {
        [
            known(Value::str(&word)).unwrap(),
            known(Value::str(&value)).unwrap(),
        ]
    });
    Some(lower(plan, values.collect()).map(|value| value.js))
}

pub(super) fn definitions() -> String {
    format!(
        "const $dataLimit={};{}",
        exact_plan::bytecode::MAX_STRING,
        Helper::Data.source()
    )
}

fn lower(plan: &Plan, pairs: Vec<Entry>) -> Checked<Entry> {
    let mut fields = Vec::with_capacity(pairs.len() / 2);
    let mut dynamic = false;
    let mut pairs = pairs.into_iter();
    while let (Some(key), Some(value)) = (pairs.next(), pairs.next()) {
        let name = word(&key)?;
        dynamic |= value.value.is_none();
        if let Some(field) = attribute(plan, &name, value)? {
            fields.push(field);
        }
    }
    Ok(object(fields, dynamic))
}

fn word(key: &Entry) -> Checked<String> {
    let raw = key
        .value
        .as_ref()
        .and_then(Value::as_str)
        .ok_or_else(|| "dataset needs a declared data word".to_string())?;
    if raw == "exact-gesture" {
        return Ok("data-exact-gesture".into());
    }
    crate::projection::props::data_name(raw)
}

fn attribute(plan: &Plan, name: &str, value: Entry) -> Checked<Option<String>> {
    if name
        .strip_prefix("data-")
        .and_then(contract_lower::part_colors::property)
        .is_some()
    {
        return Ok(None);
    }
    let key = quote(name);
    let text = match value.value {
        Some(value) => match format::text(&value) {
            Some(Some(text)) => {
                crate::projection::props::part_rule(plan, name, &text)?;
                quote(&text)
            }
            Some(None) => return Ok(None),
            None => {
                return Err(format!(
                    "{name} needs text, a number or a boolean without NUL"
                ));
            }
        },
        None => {
            Helper::Data.require(plan);
            format!("$dataValue({key},{})", value.js)
        }
    };
    Ok(Some(format!("{key}:{text}")))
}

fn object(fields: Vec<String>, checked: bool) -> Entry {
    let fields = fields.join(",");
    let js = if checked {
        format!("$dataObject({{{fields}}})")
    } else {
        format!("({{{fields}}})")
    };
    entry(js, false)
}

fn lower_native(plan: &Plan, pairs: Vec<Entry>) -> Checked<Entry> {
    let mut fields = Vec::with_capacity(pairs.len() / 2);
    let mut pairs = pairs.into_iter();
    while let (Some(key), Some(value)) = (pairs.next(), pairs.next()) {
        let raw_key = key
            .value
            .as_ref()
            .and_then(Value::as_str)
            .ok_or_else(|| "native view prop needs a literal name".to_string())?;
        let quoted_key = quote(raw_key);
        match value.value {
            Some(v) => match format::text(&v) {
                Some(Some(text)) => fields.push(format!("{quoted_key}:{}", quote(&text))),
                Some(None) => {}
                None => {
                    return Err(format!(
                        "native view prop `{raw_key}` needs text, a number or a boolean without NUL"
                    ));
                }
            },
            None => {
                Helper::Data.require(plan);
                fields.push(format!(
                    "...((v)=>v===null?{{}}:{{{quoted_key}:v}})($dataValue({quoted_key},{}))",
                    value.js
                ));
            }
        }
    }
    Ok(entry(format!("({{{}}})", fields.join(",")), false))
}

pub(super) fn project_record(mut fields: Vec<Entry>, next: Option<&Instruction>) -> Checked<Entry> {
    let index = next
        .filter(|op| op.op == Opcode::Field)
        .map(|op| op.args[0] as usize)
        .filter(|&index| index < fields.len())
        .ok_or("data attributes need a direct field read from a constructed record")?;
    let selected = fields.swap_remove(index);
    if fields.iter().any(|field| field.value.is_none()) {
        return Err("construct only the selected field for a data attribute, or make the other fields constant".into());
    }
    Ok(selected)
}

#[derive(Clone, Default)]
pub(super) enum Scope {
    #[default]
    Off,
    Live,
    Layout,
    NativeView,
}

impl Scope {
    pub(super) fn live(&self) -> bool {
        matches!(self, Self::Live)
    }

    pub(super) fn enabled(&self) -> bool {
        !matches!(self, Self::Off)
    }

    pub(super) fn string(
        &self,
        plan: &Plan,
        id: u32,
        ops: &[Instruction],
        at: usize,
    ) -> Option<Entry> {
        let mut entry = known(Value::str(plan.str(exact_plan::StrId(id))))?;
        if matches!(self, Self::Layout) {
            entry.data_key = ops.get(at + 1).map(|next| (ops[at].pc, next.pc));
        }
        Some(entry)
    }

    pub(super) fn group(&self, ops: &[Instruction], at: usize) -> bool {
        matches!(self, Self::Live | Self::Layout | Self::NativeView)
            && at + 2 == ops.len()
            && ops[at + 1].op == Opcode::Return
    }

    pub(super) fn lower_group(
        &self,
        plan: &Plan,
        stack: &mut Vec<Entry>,
        count: u32,
        end: usize,
    ) -> Checked<Entry> {
        let start = stack
            .len()
            .checked_sub(count as usize * 2)
            .ok_or("dataset word and value arguments")?;
        let pairs = stack.split_off(start);
        if matches!(self, Self::NativeView) {
            return lower_native(plan, pairs);
        }
        if !matches!(self, Self::Layout) {
            return lower(plan, pairs);
        }
        // Use the bytecode keys left on the expression stack. A string inside
        // a value can have the same spelling as a key.
        let mut words = Vec::with_capacity(count as usize);
        let mut end = end;
        for pair in pairs.chunks_exact(2).rev() {
            let key = &pair[0];
            let (pc, start) = key.data_key.ok_or("dataset needs a literal bytecode key")?;
            if start >= end {
                return Err("dataset needs a complete value for every key".into());
            }
            words.push(Word {
                name: word(key)?,
                range: start..end,
            });
            end = pc;
        }
        words.reverse();
        Ok(Entry {
            data_words: words,
            ..Entry::default()
        })
    }
}

#[derive(Clone)]
pub(super) struct Word {
    name: String,
    range: Range<usize>,
}

fn layout_words(plan: &Plan, code: Code, mut scope: super::Scope) -> Checked<Vec<Word>> {
    // Find the keys on the expression stack, before any JavaScript is emitted.
    let draft = Plan::new(plan);
    scope.authored_data = Scope::Layout;
    Ok(lower_checked(
        &draft,
        code,
        &scope,
        Some(&mut Vec::new()),
        &mut false,
        None,
    )?
    .data_words)
}

/// Reserved part colors are literal, even beside live authored data words.
pub(crate) fn surface_colors<'a>(
    plan: &'a Plan,
    code: Code,
) -> Checked<Vec<(&'static str, &'a str)>> {
    use exact_plan::{Opcode, StrId};
    let bytes = plan.code(code);
    let string = |i: Instruction| (i.op == Opcode::Str).then(|| plan.str(StrId(i.args[0] as u32)));
    if !exact_plan::bytecode::instructions(bytes)
        .flatten()
        .filter_map(&string)
        .any(|s| contract_lower::part_colors::property(s).is_some())
    {
        return Ok(Vec::new());
    }
    let mut colors = Vec::new();
    for Word { name, range } in layout_words(plan, code, Default::default())? {
        if let Some(prop) = name
            .strip_prefix("data-")
            .and_then(contract_lower::part_colors::property)
        {
            let mut ops = exact_plan::bytecode::instructions(&bytes[range]);
            let text = ops
                .next()
                .and_then(Result::ok)
                .and_then(&string)
                .filter(|_| ops.next().is_none())
                .ok_or_else(|| format!("{prop} needs literal colors"))?;
            colors.push((prop, text));
        }
    }
    Ok(colors)
}

pub(crate) fn snapshot_words(plan: &Plan, code: Code, scope: super::Scope) -> Checked<Vec<String>> {
    if !dataset_reads_runtime(plan, code) {
        return Ok(Vec::new());
    }
    let words = layout_words(plan, code, scope)?;
    Ok(words
        .into_iter()
        .filter_map(|Word { name, range }| {
            let value = Code {
                offset: code.offset + range.start as u32,
                len: range.len() as u32,
            };
            dataset_reads_runtime(plan, value).then_some(name)
        })
        .collect())
}

pub(crate) fn guard_resource_turn(
    plan: &Plan,
    js: &mut String,
    mut runtime: String,
    finite: bool,
) -> Checked<String> {
    let values = (0..crate::resource::slots(plan).len())
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>()
        .join(",");
    js.push_str(&format!(
        "const read=()=>[{values}],restore=v=>{{[{values}]=v}};"
    ));
    if finite {
        js.push_str(include_str!("finite.js"));
    }
    // A refresh asks nothing of a resource whose gate is closed, so it marks nothing pending.
    let turn = include_str!("resource-turn.js");
    if plan.resources.iter().any(|r| !r.gate.is_empty()) {
        js.push_str(&crate::active::events::replace_once(
            turn,
            "resource.pending=true;resource.failed=false;",
            "if(!resource.gate())return;resource.pending=true;resource.failed=false;",
        )?);
    } else {
        js.push_str(turn);
    }
    let mark_failed = "resource.pending=false;resource.failed=true;resource.failure=['error',turn.error.message,'']";
    let fail = format!("const fail=()=>{{{mark_failed}}};turn(fail)==='CommitRefused'&&fail()");
    let recover = if plan.resources.is_empty() {
        format!("{{{fail}}}return verdict;")
    } else if infallible_status_recovery(plan) {
        format!("{{turn(()=>{{{mark_failed};}});}}return verdict=result;")
    } else {
        format!("{{{fail};}}return verdict=result;")
    };
    let settle = format!("if(!kind)resource.value=value;}});if(result==='CommitRefused'){recover}");
    for (anchor, replacement) in [
        (
            "entry.status='Consumed';resource.pending=false;",
            "entry.status='Consumed';const result=turn(()=>{resource.pending=false;",
        ),
        (
            "if(!kind)resource.value=value;gates();render();return 'Accepted';",
            settle.as_str(),
        ),
        (
            "if(resource.enabled)ask(index,before[index]===false);else cancel(resource);",
            "effects.push(()=>{if(resource.enabled)ask(index,before[index]===false);else cancel(resource);});",
        ),
        ("gates();render();", "turn(()=>{});"),
    ] {
        runtime = crate::active::events::replace_once(&runtime, anchor, replacement)?;
    }
    Ok(runtime)
}

fn infallible_status_recovery(plan: &Plan) -> bool {
    // Recovery restores the last accepted inputs and changes only status.
    // An ungated source has no gate evaluation that could refuse that change.
    if plan.resources.len() != 1 || !plan.resources[0].gate.is_empty() {
        return false;
    }
    let inputs = plan
        .view_bindings()
        .filter(|b| {
            b.kind != exact_plan::BindingKind::Prop
                || b.id != exact_kernel_style::PropId::Text as u16
                || !status_text(plan, b.expr)
        })
        .map(|b| b.expr)
        .chain(plan.regions.iter().flat_map(|r| [r.subject, r.key]))
        .chain(plan.derives.iter().map(|d| d.body))
        .chain(
            plan.view_handlers()
                .flat_map(|h| crate::active::handler_codes(plan, &h)),
        )
        .collect();
    !crate::active::walk(plan, inputs).iter().any(|i| {
        matches!(
            i.op,
            Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
        )
    })
}

fn status_text(plan: &Plan, code: Code) -> bool {
    use Opcode::{
        BindLocal, Call, DropLocal, FailedResource, FailureResource, Field, Jump, JumpIfNone,
        LoadLocal, PendingResource, Pop, Return, Str, Unwrap,
    };
    let mut instructions = exact_plan::bytecode::instructions(plan.code(code)).map(Result::unwrap);
    let Some(status) = instructions.next() else {
        return false;
    };
    match status.op {
        PendingResource | FailedResource => {
            instructions
                .next()
                .is_some_and(|i| i.op == Call && i.args[0] == Stdlib::ToString as u64)
                && instructions.map(|i| i.op).eq([Return])
        }
        // An option match that reads the failure code or prints a literal.
        FailureResource => {
            let tail: Vec<_> = instructions.collect();
            tail.iter().map(|i| i.op).eq([
                JumpIfNone, Unwrap, BindLocal, LoadLocal, Field, DropLocal, Jump, Pop, Str, Return,
            ]) && tail[0].args[0] == tail[7].pc as u64
                && tail[3].args[0] == 0
                && tail[4].args[0] == 0
                && tail[6].args[0] == tail[9].pc as u64
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "dataset_tests.rs"]
mod tests;
