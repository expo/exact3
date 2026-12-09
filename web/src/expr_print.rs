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
        Opcode::Neg | Opcode::Not | Opcode::I53Neg | Opcode::IntToFloat => Some(1),
        Opcode::Add
        | Opcode::Concat
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        | Opcode::I53Add
        | Opcode::I53Sub
        | Opcode::I53Mul
        | Opcode::I53Div
        | Opcode::I53Rem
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
    } else if matches!(
        op,
        Opcode::I53Add
            | Opcode::I53Sub
            | Opcode::I53Mul
            | Opcode::I53Div
            | Opcode::I53Rem
            | Opcode::I53Neg
            | Opcode::IntToFloat
    ) {
        match op {
            Opcode::I53Add => format!("$i53Add({},{})", args[0].as_ref(), args[1].as_ref()),
            Opcode::I53Sub => format!("$i53Sub({},{})", args[0].as_ref(), args[1].as_ref()),
            Opcode::I53Mul => format!("$i53Mul({},{})", args[0].as_ref(), args[1].as_ref()),
            Opcode::I53Div => format!("$i53Div({},{})", args[0].as_ref(), args[1].as_ref()),
            Opcode::I53Rem => format!("$i53Rem({},{})", args[0].as_ref(), args[1].as_ref()),
            Opcode::I53Neg => format!("$i53Neg({})", args[0].as_ref()),
            Opcode::IntToFloat => format!("({})", args[0].as_ref()),
            _ => unreachable!(),
        }
    } else {
        let Disposition::Lowered(form) = opcode(op) else {
            unreachable!("primitive opcode {op:?}");
        };
        print(form, args)
    }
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

pub(super) fn check_list(plan: &Plan, value: &mut Entry) {
    use exact_runner::vm::{MAX_VALUE_BYTES, MAX_VALUE_DEPTH, MAX_VALUE_NODES};
    Helper::CheckedList.require(plan);
    value.js = format!(
        "$checkedList({},{MAX_VALUE_BYTES},{MAX_VALUE_NODES},{MAX_VALUE_DEPTH})",
        value.js
    );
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
    let mut value = match function(f) {
        Disposition::Lowered(_) if f == Stdlib::ToString && (args[0].js == "v" || scalarless) => {
            Err("resource text needs a scalar projection".into())
        }
        Disposition::Lowered(form) => {
            if let Some(helper) = function_helper(f) {
                *traps |= matches!(helper, Helper::Range | Helper::Clamp);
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
