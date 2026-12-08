use super::{entry, function, function_helper, known, opcode, Checked, Disposition, Entry, Helper};
use crate::plan::Plan;
use crate::resource::{guarded, quote};
use exact_plan::{Opcode, Stdlib, Value};

/// `form` with `{0}`, `{1}` and `{2}` replaced by the arguments, in one pass.
pub(crate) fn print(form: &str, args: &[impl AsRef<str>]) -> String {
    let mut out = String::new();
    let mut rest = form;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        match rest[at + 1..]
            .split_once('}')
            .and_then(|(n, after)| Some((args.get(n.parse::<usize>().ok()?)?, after)))
        {
            Some((arg, after)) => {
                out.push_str(arg.as_ref());
                rest = after;
            }
            None => {
                out.push('{');
                rest = &rest[at + 1..];
            }
        }
    }
    out + rest
}

pub(crate) fn conditional(condition: &str, yes: &str, no: &str) -> String {
    format!("({condition}?{yes}:{no})")
}

pub(crate) fn primitive_arity(op: Opcode) -> Option<usize> {
    match op {
        Opcode::Neg | Opcode::Not => Some(1),
        Opcode::Add
        | Opcode::Concat
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        | Opcode::Eq
        | Opcode::Ne
        | Opcode::Lt
        | Opcode::Le
        | Opcode::Gt
        | Opcode::Ge => Some(2),
        _ => None,
    }
}

pub(crate) fn primitive(op: Opcode, args: &[impl AsRef<str>], scalar: bool) -> String {
    if matches!(op, Opcode::Eq | Opcode::Ne) {
        let (a, b) = (args[0].as_ref(), args[1].as_ref());
        match (op, scalar) {
            (Opcode::Eq, true) => format!("({a}==={b})"),
            (Opcode::Ne, true) => format!("({a}!=={b})"),
            (Opcode::Eq, false) => format!("(equal({a},{b}))"),
            _ => format!("(!equal({a},{b}))"),
        }
    } else {
        let Disposition::Lowered(form) = opcode(op) else {
            unreachable!("primitive opcode {op:?}");
        };
        print(form, args)
    }
}

pub(super) fn merge_entries(
    no: &mut [Entry],
    yes: Vec<Entry>,
    test: &Entry,
    mut arms: Option<(&mut String, &mut String, String)>,
) -> Checked<()> {
    if no.len() != yes.len() {
        return Err("resource conditional arms need equal stack and local shapes".into());
    }
    for (index, (no, yes)) in no.iter_mut().zip(yes).enumerate() {
        let source = |value: &Entry| {
            value
                .binding
                .as_ref()
                .map(|(js, _)| js.clone())
                .unwrap_or_else(|| value.js.clone())
        };
        let (yes_js, no_js) = (source(&yes), source(no));
        if yes_js != no_js {
            let js = if let Some((yes, no, prefix)) = arms.as_mut() {
                let name = format!("{prefix}{index}");
                yes.push_str(&format!("var {name}={yes_js};"));
                no.push_str(&format!("var {name}={no_js};"));
                name
            } else {
                conditional(&test.js, &yes_js, &no_js)
            };
            *no = Entry {
                option: yes.option || no.option,
                ..entry(js, yes.scalar && no.scalar)
            };
        }
    }
    Ok(())
}

/// A constant as script, where it has one.
pub(super) fn literal(v: &Value) -> Option<String> {
    match v {
        // A negative constant keeps its sign apart from an operator before it.
        Value::Number(n) if n.is_finite() => Some(if n.is_sign_negative() {
            format!("({n})")
        } else {
            n.to_string()
        }),
        Value::Float(n) if n.is_finite() => {
            let n = if *n == 0.0 { 0.0 } else { *n };
            Some(if n.is_sign_negative() {
                format!("({n})")
            } else {
                n.to_string()
            })
        }
        Value::Int(i) => Some(if *i < 0 {
            format!("({i})")
        } else {
            i.to_string()
        }),
        Value::Bool(b) => Some(b.to_string()),
        Value::Option(None) => Some("null".into()),
        Value::Option(Some(v)) if !matches!(**v, Value::Option(_)) => literal(v),
        v => v.as_str().map(quote),
    }
}

/// Whether `f` answers an option.
pub(super) fn optional_result(f: Stdlib) -> bool {
    matches!(
        f,
        Stdlib::First
            | Stdlib::At
            | Stdlib::ParseNumber
            | Stdlib::CalendarDiff
            | Stdlib::ElementFromPoint
            | Stdlib::ScalarToUtf16
            | Stdlib::Utf16ToScalar
    )
}

/// Apply the runner's standard function to arguments the build knows.
pub(crate) fn fold_function(plan: &Plan, f: Stdlib, args: &[Value]) -> Option<Value> {
    if f.arity() == 0 || f == Stdlib::PerformanceNow {
        return None;
    }
    exact_runner::stdlib::call(f, args, 0., plan, None, None, None).ok()
}

pub(crate) fn event_arguments(
    plan: &Plan,
    census: &mut crate::census::Census,
    scope: &super::Scope,
    handler: &exact_plan::HandlersRow,
    site: &str,
    body: String,
) -> String {
    let authored = handler.args.len as usize;
    if authored == 0 {
        return body;
    }
    let action = plan.action(handler.action);
    let mut scope = scope.clone();
    scope.ordered = true;
    let mut parameters = Vec::with_capacity(authored);
    let mut values = Vec::with_capacity(authored);
    let mut checks = String::new();
    for (index, (arg, param)) in handler.args.iter().zip(action.params.iter()).enumerate() {
        let code = plan.arg(arg).expr;
        let param = plan.param(param);
        let name = plan.str(param.name);
        let mut value = census.expression(plan, code, &scope, site);
        let local = format!("p{index}");
        if !name.starts_with('@')
            && crate::active::numeric(plan, param.ty)
            && guarded(plan, Some(code))
        {
            plan.facts.expr_finite.set(true);
            let name = quote(name);
            if authored == 1 {
                value = format!("finite({value},{name})");
            } else {
                checks.push_str(&format!("finite({local},{name});"));
            }
        }
        parameters.push(local);
        values.push(value);
    }
    if checks.is_empty() {
        return parameters
            .into_iter()
            .zip(values)
            .rev()
            .fold(body, |body, (local, value)| {
                format!("(({local})=>{{{body}}})({value});")
            });
    }
    format!(
        "(({})=>{{{checks}{body}}})({});",
        parameters.join(","),
        values.join(",")
    )
}

pub(super) fn joins_strings(instruction: &exact_runner::vm::Instruction) -> bool {
    instruction.op == Opcode::Call && instruction.args[0] == Stdlib::Join as u64
}

pub(super) fn check_list(plan: &Plan, value: &mut Entry) {
    use exact_runner::vm::{MAX_VALUE_BYTES, MAX_VALUE_DEPTH, MAX_VALUE_NODES};
    Helper::CheckedList.require(plan);
    value.js = format!(
        "$checkedList({},{MAX_VALUE_BYTES},{MAX_VALUE_NODES},{MAX_VALUE_DEPTH})",
        value.js
    );
}

pub(super) fn ordered_instruction(
    plan: &Plan,
    instruction: &exact_runner::vm::Instruction,
) -> bool {
    matches!(instruction.op, Opcode::Div | Opcode::Rem) || can_refuse(plan, instruction)
}

pub(super) fn can_refuse(plan: &Plan, instruction: &exact_runner::vm::Instruction) -> bool {
    let id = instruction.args[0] as usize;
    match instruction.op {
        Opcode::Concat | Opcode::Unwrap => true,
        Opcode::List => id > 1,
        Opcode::Call => Stdlib::from_wire(id as u8).is_some_and(super::call_can_refuse),
        Opcode::LoadDerive => crate::derive::read_may_refuse(plan, id as u32),
        _ => false,
    }
}

/// A standard call, folded where its arguments are constant, else printed by its disposition.
pub(super) fn call(
    plan: &Plan,
    stack: &mut Vec<Entry>,
    id: u32,
    traps: &mut bool,
    ordered: bool,
    analysed: Option<&Entry>,
) -> Checked<Entry> {
    let f = Stdlib::from_wire(id as u8).ok_or("resource standard function")?;
    let args = stack.split_off(stack.len().checked_sub(f.arity()).ok_or("call arguments")?);
    let folded = match analysed {
        Some(value) => value.value.clone(),
        None => {
            let constant: Option<Vec<Value>> = args.iter().map(|arg| arg.value.clone()).collect();
            constant.and_then(|args| fold_function(plan, f, &args))
        }
    };
    if let Some(folded) = folded.and_then(known) {
        return Ok(folded);
    }
    if ordered && f == Stdlib::Join {
        Helper::CheckedJoin.require(plan);
        *traps = true;
        return Ok(entry(
            format!(
                "$checkedJoin({},{},{})",
                args[0].js,
                args[1].js,
                exact_plan::strings::MAX_STRING
            ),
            true,
        ));
    }
    if ordered && f == Stdlib::Range {
        Helper::RangeLimit.require(plan);
    }
    if f == Stdlib::ParseNumber {
        if let Some((row, index)) = &args[0].projection {
            Helper::Parsed.require(plan);
            return Ok(Entry {
                option: true,
                ..entry(format!("$parsed({row},{index})"), false)
            });
        }
    }
    if f.localized() && args.last().and_then(|a| a.value.as_ref()?.as_str()) != Some("") {
        return Err(format!(
            "resource standard function:{f:?} in a format locale's table"
        ));
    }
    let scalarless = [".value", ".failure"]
        .iter()
        .any(|s| args.first().is_some_and(|arg| arg.js.ends_with(s)));
    let lists = [
        Stdlib::Concat,
        Stdlib::Flat,
        Stdlib::Slice,
        Stdlib::Split,
        Stdlib::Range,
        Stdlib::SortBy,
    ];
    // Slate v1 optional stdlib helpers (linked strictly on demand; 0 B unused on apps/hello).
    let slate_form = match f {
        Stdlib::Scalars => Some("[...{0}].length"),
        Stdlib::Utf16Length => Some("{0}.length"),
        Stdlib::Utf8Bytes => Some("new TextEncoder().encode({0}).length"),
        Stdlib::ScalarToUtf16 => Some("$s2u16({0},{1})"),
        Stdlib::Utf16ToScalar => Some("$u162s({0},{1})"),
        Stdlib::SliceScalars => Some("$sliceScalars({0},{1},{2})"),
        Stdlib::Clamp => Some("$clamp({0},{1},{2})"),
        Stdlib::ListLength => Some("{0}.length"),
        _ => None,
    };
    let mut value = if let Some(form) = slate_form {
        if let Some(helper) = function_helper(f) {
            *traps |= matches!(helper, Helper::Clamp);
            helper.require(plan);
        }
        let option = optional_result(f);
        Ok(Entry {
            option,
            ..entry(print(form, &args), !option)
        })
    } else {
        match function(f) {
            Disposition::Lowered(_)
                if f == Stdlib::ToString && (args[0].js == "v" || scalarless) =>
            {
                Err("resource text needs a scalar projection".into())
            }
            Disposition::Lowered(form) => {
                if let Some(helper) = function_helper(f) {
                    *traps |= matches!(helper, Helper::Range);
                    helper.require(plan);
                }
                let option = optional_result(f);
                Ok(Entry {
                    option,
                    ..entry(print(form, &args), !option && !lists.contains(&f))
                })
            }
            Disposition::Elsewhere(_) if plan.router.is_some() && f != Stdlib::PerformanceNow => {
                let mut args = args.into_iter().map(|a| a.js).collect();
                Ok(entry(crate::routes::call(plan, f, &mut args)?, false))
            }
            _ => Err(format!("resource standard function:{f:?}")),
        }
    }?;
    if ordered && super::calls::check(f) == super::calls::CallCheck::StringExtent {
        Helper::CheckedText.require(plan);
        *traps = true;
        value.js = format!(
            "$checkedText({},{})",
            value.js,
            exact_plan::strings::MAX_STRING
        );
    }
    Ok(value)
}
