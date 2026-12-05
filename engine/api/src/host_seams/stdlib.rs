//! The roster's implementations — once, here, deterministic.
//!
//! @ref LLP 1004 D4 (formatting is a roster entry, added by fixture)
//!
//! Every entry the plan format's `stdlib` table names has exactly one body
//! here, in the router conversion module, in the linked `format` module
//! (LLP 1054.000.003 D8), or in the leaf `exact-stdlib`, whose bodies the
//! core's evaluator calls as well. Formatting is `en-US` at a fixed UTC offset the
//! call names, by design: a deterministic string is what the corpus and the
//! agent compare, and the web's `Intl` is its oracle.

use exact_plan::{Plan, Stdlib, Value};

/// Why a standard function could not produce its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallError {
    /// The arguments do not fit the function.
    TypeMismatch,
    /// The host omitted a capability used by this call.
    MissingCapability(&'static str),
    /// Interpolation would exceed the VM's string budget.
    StringTooLong,
}

/// The optional capability a standard call uses in this plan.
/// Default-locale time formatting stays in core when no format data is carried.
pub(crate) fn required_capability(f: Stdlib, plan: &Plan) -> Option<&'static str> {
    use Stdlib::*;
    match f {
        FormatTime if plan.format.is_none() => None,
        FormatTime | FormatDate | FormatNumber | ToFixed | FormatDecimal | FormatDay => {
            Some("format")
        }
        Frame | Measure | RangeFrame | ElementFromPoint | ElementsFromPoint | QuerySelectorAll => {
            Some("geometry")
        }
        Open | Push | Replace | Back | Select | Go | Stack | Top | Depth | Params | SearchParam
        | Fragment | SharedFiles => Some("router"),
        _ => None,
    }
}

/// Call `f` with `args` (already arity-checked).
pub fn call(
    f: Stdlib,
    args: &[Value],
    now_ms: f64,
    plan: &Plan,
    router: Option<&dyn super::router::RouterEval>,
    format: super::format::FormatLink,
    geometry: Option<&dyn super::vm::GeometryReader>,
) -> Result<Value, CallError> {
    let missing = match required_capability(f, plan) {
        Some("format") => format.is_none(),
        Some("geometry") => geometry.is_none(),
        Some("router") => router.is_none(),
        _ => false,
    };
    if missing {
        return Err(CallError::MissingCapability(
            required_capability(f, plan).unwrap(),
        ));
    }
    if f == Stdlib::T {
        // The compiler proved the key and placeholder names. Check the
        // expanded byte length before allocating the translated string.
        let text = args
            .first()
            .and_then(Value::as_str)
            .zip(args.get(1).and_then(Value::as_str))
            .and_then(|(locale, key)| plan.localized(locale, key))
            .ok_or(CallError::TypeMismatch)?;
        let Some(Value::List(pairs)) = args.get(2) else {
            return Err(CallError::TypeMismatch);
        };
        return exact_plan::strings::fill(
            text,
            |name| {
                pairs
                    .chunks_exact(2)
                    .find(|pair| pair[0].as_str() == Some(name))
                    .and_then(|pair| pair[1].as_str())
            },
            super::vm::MAX_STRING,
        )
        .map(|s| Value::str(&s))
        .ok_or(CallError::StringTooLong);
    }
    if let Some(v) = text(f, args)? {
        return Ok(v);
    }
    let v = call_value(f, args, now_ms, plan, router, format, geometry)
        .ok_or(CallError::TypeMismatch)?;
    // An encoding is a string the expression builds, bounded like the rest
    // (LLP 1090 D6), checked after the route segment's empty and dot refusal.
    if matches!(f, Stdlib::EncodeURIComponent | Stdlib::EncodeRouteSegment)
        && v.as_str().is_some_and(|s| s.len() > super::vm::MAX_STRING)
    {
        return Err(CallError::StringTooLong);
    }
    Ok(v)
}

/// The string functions that build a string (LLP 1088 D2), each bounded by
/// `MAX_STRING` alone, as one call counted as its whole output; `None` for
/// every other entry.
fn text(f: Stdlib, args: &[Value]) -> Result<Option<Value>, CallError> {
    use super::{strings, vm::MAX_STRING};
    let s = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .ok_or(CallError::TypeMismatch)
    };
    let n = |i: usize| {
        args.get(i)
            .and_then(Value::as_number)
            .ok_or(CallError::TypeMismatch)
    };
    Ok(Some(match f {
        Stdlib::Slice => Value::str(&strings::slice(s(0)?, n(1)?, n(2)?)),
        Stdlib::ReplaceAll => Value::str(
            &strings::replace_all(s(0)?, s(1)?, s(2)?, MAX_STRING)
                .map_err(|_| CallError::StringTooLong)?,
        ),
        // The case tables through `text-transform`'s link, which a web
        // artifact holds only when its plan uses them (LLP 1047 D6 refuses
        // one that does not at boot); unlinked, a trap.
        Stdlib::ToLowerCase | Stdlib::ToUpperCase => {
            let map = match f {
                Stdlib::ToLowerCase => exact_style_api::css::text_transform::linked_lowercase(),
                _ => exact_style_api::css::text_transform::linked_uppercase(),
            };
            let map = map.ok_or(CallError::TypeMismatch)?;
            let out = map(s(0)?, MAX_STRING).ok_or(CallError::StringTooLong)?;
            if out == s(0)? {
                args[0].clone()
            } else {
                Value::str(&out)
            }
        }
        _ => return Ok(None),
    }))
}

fn call_value(
    f: Stdlib,
    args: &[Value],
    now_ms: f64,
    plan: &Plan,
    router: Option<&dyn super::router::RouterEval>,
    format: super::format::FormatLink,
    geometry: Option<&dyn super::vm::GeometryReader>,
) -> Option<Value> {
    let num = |i: usize| args.get(i).and_then(Value::as_number);
    Some(match f {
        // @ref LLP 1051.000 D1/D2 — an action's reads, through the linked
        // geometry. The compiler admits them nowhere else, and a host refuses
        // a plan that reads geometry it doesn't link (LLP 1047 D6).
        Stdlib::Frame
        | Stdlib::RangeFrame
        | Stdlib::Measure
        | Stdlib::ElementFromPoint
        | Stdlib::ElementsFromPoint
        | Stdlib::QuerySelectorAll => return geometry?.read(plan, f, args),
        // @ref LLP 1038 D3/D9 — pure verbs and typed reads over the plan shapes.
        Stdlib::Open
        | Stdlib::Push
        | Stdlib::Replace
        | Stdlib::Back
        | Stdlib::Select
        | Stdlib::Go
        | Stdlib::Stack
        | Stdlib::Top
        | Stdlib::Depth
        | Stdlib::Params
        | Stdlib::SearchParam
        | Stdlib::Fragment
        | Stdlib::SharedFiles => {
            return router?.eval_call(plan, f, args);
        }
        Stdlib::EncodeURIComponent => {
            Value::str(&exact_route::encode_uri_component(args.first()?.as_str()?))
        }
        Stdlib::EncodeRouteSegment => {
            match exact_route::encode_route_segment(args.first()?.as_str()?) {
                Ok(encoded) => Value::str(&encoded),
                Err(error) => {
                    router?.eval_refuse("path", &error.message);
                    return None;
                }
            }
        }
        // The web's `String.prototype.includes`, `startsWith` and `endsWith`:
        // literal, case-sensitive, and the empty needle matches. A substring
        // of well-formed text is the same in UTF-8 and UTF-16, so Rust's
        // searches answer as JavaScript's do.
        Stdlib::Includes => Value::Bool(args.first()?.as_str()?.contains(args.get(1)?.as_str()?)),
        Stdlib::StartsWith => {
            Value::Bool(args.first()?.as_str()?.starts_with(args.get(1)?.as_str()?))
        }
        Stdlib::EndsWith => Value::Bool(args.first()?.as_str()?.ends_with(args.get(1)?.as_str()?)),
        // `String.prototype.indexOf` (LLP 1088 §9.1); a list's is the VM's.
        Stdlib::IndexOf => Value::Number(super::strings::index_of(
            args.first()?.as_str()?,
            args.get(1)?.as_str()?,
        )),
        Stdlib::Trim => {
            let v = args.first()?;
            let s = v.as_str()?;
            let trimmed = exact_stdlib::text::trim(s);
            if trimmed.len() == s.len() {
                v.clone()
            } else {
                Value::str(trimmed)
            }
        }
        Stdlib::PerformanceNow => Value::Number(now_ms),
        // The core's `en-US`; another format locale's data is the linked
        // capability's (LLP 1054.000.003 D6).
        Stdlib::FormatTime => match (args.get(2)?.as_str()?, args.get(3)?.as_str()?) {
            ("short", "") => format_time(num(0)?, num(1)?),
            ("2-digit", "") => format_time_two_digit(num(0)?, num(1)?),
            ("short" | "2-digit", _) if required_capability(f, plan) == Some("format") => {
                return format?(f, args, plan)
            }
            _ => return None,
        },
        // @ref LLP 1054.000.003 D8 — the linked capability, or a trap.
        Stdlib::FormatDate
        | Stdlib::FormatNumber
        | Stdlib::ToFixed
        | Stdlib::FormatDecimal
        | Stdlib::FormatDay => return format?(f, args, plan),
        Stdlib::Length => Value::Number(match args.first()? {
            Value::List(items) => items.len() as f64,
            v => exact_stdlib::text::length(v.as_str()?) as f64,
        }),
        Stdlib::IsEmpty => Value::Bool(match args.first()? {
            Value::List(items) => items.is_empty(),
            v => v.as_str()?.is_empty(),
        }),
        Stdlib::ToString => match args.first()? {
            Value::Number(n) => assembled(|s| push_number(*n, s)),
            Value::Bool(b) => Value::str(if *b { "true" } else { "false" }),
            v if v.is_str() => v.clone(),
            _ => return None,
        },
        Stdlib::First => match args.first()? {
            Value::List(items) => items
                .first()
                .cloned()
                .map_or(Value::Option(None), Value::some),
            _ => return None,
        },
        // `Array.prototype.at` (LLP 1006 §3): the index as ToIntegerOrInfinity
        // makes it (NaN is 0, fractions truncate toward zero), a negative one
        // counted from the end, and `none` where JavaScript answers undefined.
        Stdlib::At => match (args.first()?, args.get(1)?) {
            (Value::List(items), Value::Number(i)) => {
                match exact_stdlib::number::at_index(items.len(), *i) {
                    Some(at) => Value::some(items[at].clone()),
                    None => Value::Option(None),
                }
            }
            _ => return None,
        },
        // @ref LLP 1017.003 D5 — opcodes with a callback body, never a
        // call; `join` is the VM's, which bounds the string it makes, and so
        // are `concat`, `split`, `range` and `flat` (LLP 1088 §9.1), which build a list.
        Stdlib::Map
        | Stdlib::Filter
        | Stdlib::Join
        | Stdlib::Concat
        | Stdlib::Split
        | Stdlib::Sum
        | Stdlib::SortBy
        | Stdlib::Range
        | Stdlib::Flat => return None,
        Stdlib::Floor => Value::Number(num(0)?.floor()),
        // `Math.sin` and `Math.cos` through the pinned `libm`, so every
        // native target computes the same bits (LLP 1003 §7).
        Stdlib::Sin => Value::Number(exact_motion::math::sin(num(0)?)),
        Stdlib::Cos => Value::Number(exact_motion::math::cos(num(0)?)),
        // @ref LLP 1102 §3.1, §3.2, §3.4 — `Math.ceil`, `Math.round`, a strict
        // `Number()`, and an age's calendar count.
        Stdlib::Ceil => Value::Number(num(0)?.ceil()),
        Stdlib::Round => Value::Number(js_round(num(0)?)),
        Stdlib::ParseNumber => parse_number(args.first()?.as_str()?)
            .map_or(Value::Option(None), |n| Value::some(Value::Number(n))),
        Stdlib::CalendarDiff => {
            let months = match args.get(2)?.as_str()? {
                "years" => false,
                "months" => true,
                _ => return None,
            };
            calendar_diff(args.first()?.as_str()?, args.get(1)?.as_str()?, months)
                .map_or(Value::Option(None), |n| {
                    Value::some(Value::Number(n as f64))
                })
        }
        Stdlib::Max => Value::Number(js_max(num(0)?, num(1)?)),
        Stdlib::Min => Value::Number(js_min(num(0)?, num(1)?)),
        Stdlib::T => unreachable!("interpolation is bounded by call"),
        Stdlib::Slice | Stdlib::ReplaceAll | Stdlib::ToLowerCase | Stdlib::ToUpperCase => {
            unreachable!("strings are bounded by call")
        }
    })
}

pub use super::lists::JoinError;

/// `join(list, separator)` (LLP 1017.003 D4): [`super::lists::join_into`]'s text as a
/// value, a list of one string being that string.
pub fn join(args: &[Value], limit: usize) -> Result<Value, JoinError> {
    let [Value::List(items), separator] = args else {
        return Err(JoinError::Type);
    };
    let separator = separator.as_str().ok_or(JoinError::Type)?;
    if let [only] = &items[..] {
        if only.is_str() {
            return Ok(only.clone());
        }
    }
    let mut result = Ok(());
    let v = assembled(|out| result = super::lists::join_into(items, separator, limit, out));
    result.map(|()| v)
}

/// A native module's props (LLP 1024 D1): `pairs` alternate key and value,
/// keys already in canonical order. Every value is carried as a string (a
/// number as JavaScript prints it); an option's `none` leaves its key out.
/// Escaping is JSON's, deterministic: `"`, `\\` and C0 controls only. A key
/// that is the list `[name, schema]` carries its value as JSON text by the
/// schema (a package view's record or list prop, LLP 1133.021 §9 item 1,
/// `contract_lower`'s `native_typed.rs`).
pub fn native_props(pairs: &[Value]) -> Option<String> {
    fn quote(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    let mut out = String::from("{");
    for pair in pairs.chunks(2) {
        let [key, value] = pair else { return None };
        let value = match value {
            Value::Option(None) => continue,
            Value::Option(Some(inner)) => inner.as_ref(),
            v => v,
        };
        let (key, schema) = match key {
            Value::List(k) => {
                let [name, schema] = &k[..] else { return None };
                let schema: serde_json::Value = serde_json::from_str(schema.as_str()?).ok()?;
                (name.as_str()?, Some(schema))
            }
            k => (k.as_str()?, None),
        };
        let text = match (value, schema) {
            (v, Some(schema)) => {
                let mut text = String::new();
                typed_json(v, &schema, &mut text, &quote)?;
                text
            }
            (v, None) if v.is_str() => v.as_str().unwrap_or_default().to_string(),
            (Value::Number(n), None) => format_number(*n),
            (Value::Bool(b), None) => b.to_string(),
            _ => return None,
        };
        if out.len() > 1 {
            out.push(',');
        }
        quote(key, &mut out);
        out.push(':');
        quote(&text, &mut out);
    }
    out.push('}');
    Some(out)
}

/// `v` as JSON by `schema` (`native_props`), as `budget.js`'s `NP` writes
/// it with `JSON.stringify`: a record's `none` field left out.
fn typed_json(
    v: &Value,
    schema: &serde_json::Value,
    out: &mut String,
    quote: &dyn Fn(&str, &mut String),
) -> Option<()> {
    let at = |k: &str| schema.get(k);
    match v {
        Value::Option(None) => out.push_str("null"),
        Value::Option(Some(inner)) => typed_json(inner, at("o").unwrap_or(schema), out, quote)?,
        Value::List(items) => {
            let item = at("l")?;
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                typed_json(x, item, out, quote)?;
            }
            out.push(']');
        }
        Value::Record(fields) => {
            let names = at("r")?.as_array()?;
            out.push('{');
            let mut first = true;
            for (field, x) in names.iter().zip(fields.iter()) {
                if matches!(x, Value::Option(None)) {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                quote(field[0].as_str()?, out);
                out.push(':');
                typed_json(x, &field[1], out, quote)?;
            }
            out.push('}');
        }
        v if v.is_str() => quote(v.as_str()?, out),
        Value::Number(n) if n.is_finite() => push_number(*n, out),
        Value::Number(_) => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        _ => return None,
    }
    Some(())
}

/// JavaScript's decimal/exponent boundaries over Rust's shortest-round-trip printer.
pub fn format_number(n: f64) -> String {
    let mut out = String::new();
    push_number(n, &mut out);
    out
}

/// [`format_number`], appended to `out`: JavaScript's `String(n)`
/// ([`exact_num::push_js`]).
pub fn push_number(n: f64, out: &mut String) {
    exact_num::push_js(n, out);
}

thread_local! {
    /// Text a value is assembled in before it is copied, once, into its own
    /// shared string: a string value costs one allocation, not two.
    static SCRATCH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// A string value made by `build` in the scratch text.
pub fn assembled(build: impl FnOnce(&mut String)) -> Value {
    SCRATCH.with(|s| match s.try_borrow_mut() {
        Ok(mut s) => {
            s.clear();
            build(&mut s);
            let v = Value::str(&s);
            // A long one does not keep its capacity.
            if s.capacity() > 4096 {
                *s = String::new();
            }
            v
        }
        Err(_) => {
            let mut s = String::new();
            build(&mut s);
            Value::str(&s)
        }
    })
}

pub use exact_stdlib::number::{js_max, js_min, js_round, parse_number};
pub use exact_stdlib::time::calendar_diff;

/// `formatTime(epochMs, utcOffset, "short")` in `en-US` ([`exact_stdlib::time::format_time`]).
pub fn format_time(epoch_ms: f64, utc_offset: f64) -> Value {
    Value::str(&exact_stdlib::time::format_time(
        epoch_ms, utc_offset, false,
    ))
}

/// `formatTime(epochMs, utcOffset, "2-digit")` in `en-US`.
pub fn format_time_two_digit(epoch_ms: f64, utc_offset: f64) -> Value {
    Value::str(&exact_stdlib::time::format_time(epoch_ms, utc_offset, true))
}
