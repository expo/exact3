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
    router: Option<&dyn crate::runner::Routing>,
    format: crate::runner::FormatLink,
    geometry: Option<&crate::geometry::GeometryEnv<'_>>,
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
            crate::vm::MAX_STRING,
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
        && v.as_str().is_some_and(|s| s.len() > crate::vm::MAX_STRING)
    {
        return Err(CallError::StringTooLong);
    }
    Ok(v)
}

/// The string functions that build a string (LLP 1088 D2), each bounded by
/// `MAX_STRING` alone, as one call counted as its whole output; `None` for
/// every other entry.
fn text(f: Stdlib, args: &[Value]) -> Result<Option<Value>, CallError> {
    use crate::{strings, vm::MAX_STRING};
    let s = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .ok_or(CallError::TypeMismatch)
    };
    let n = |i: usize| {
        args.get(i)
            .and_then(|v| match v {
                Value::Int(k) => Some(*k as f64),
                other => other.as_number(),
            })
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
                Stdlib::ToLowerCase => exact_kernel::linked_lowercase(),
                _ => exact_kernel::linked_uppercase(),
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
    router: Option<&dyn crate::runner::Routing>,
    format: crate::runner::FormatLink,
    geometry: Option<&crate::geometry::GeometryEnv<'_>>,
) -> Option<Value> {
    let num = |i: usize| {
        args.get(i).and_then(|v| match v {
            Value::Int(k) => Some(*k as f64),
            other => other.as_number(),
        })
    };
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
        | Stdlib::Reset
        | Stdlib::Stack
        | Stdlib::Top
        | Stdlib::Depth
        | Stdlib::Params
        | Stdlib::SearchParam
        | Stdlib::Fragment
        | Stdlib::SharedFiles => {
            return router?.call(plan, f, args);
        }
        Stdlib::EncodeURIComponent => {
            Value::str(&exact_route::encode_uri_component(args.first()?.as_str()?))
        }
        Stdlib::EncodeRouteSegment => {
            match exact_route::encode_route_segment(args.first()?.as_str()?) {
                Ok(encoded) => Value::str(&encoded),
                Err(error) => {
                    router?.refuse("path", &error.message);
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
        Stdlib::IndexOf => Value::Number(crate::strings::index_of(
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
            Value::Int(i) => Value::str(&i.to_string()),
            Value::Float(n) => assembled(|s| push_number(if *n == 0.0 { 0.0 } else { *n }, s)),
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
            (Value::List(items), Value::Int(i)) => {
                match exact_stdlib::number::at_index(items.len(), *i as f64) {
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
        Stdlib::Max => match (args.first()?, args.get(1)?) {
            (Value::Int(a), Value::Int(b)) => Value::Int((*a).max(*b)),
            (Value::Float(a), Value::Float(b)) => {
                let r = js_max(*a, *b);
                Value::Float(if r == 0.0 { 0.0 } else { r })
            }
            _ => Value::Number(js_max(num(0)?, num(1)?)),
        },
        Stdlib::Min => match (args.first()?, args.get(1)?) {
            (Value::Int(a), Value::Int(b)) => Value::Int((*a).min(*b)),
            (Value::Float(a), Value::Float(b)) => {
                let r = js_min(*a, *b);
                Value::Float(if r == 0.0 { 0.0 } else { r })
            }
            _ => Value::Number(js_min(num(0)?, num(1)?)),
        },
        Stdlib::T => unreachable!("interpolation is bounded by call"),
        Stdlib::Slice | Stdlib::ReplaceAll | Stdlib::ToLowerCase | Stdlib::ToUpperCase => {
            unreachable!("strings are bounded by call")
        }
        Stdlib::Scalars => Value::Int(exact_plan::numeric::string_scalars(args.first()?.as_str()?)),
        Stdlib::Utf16Length => Value::Int(exact_plan::numeric::string_utf16_len(
            args.first()?.as_str()?,
        )),
        Stdlib::Utf8Bytes => Value::Int(exact_plan::numeric::string_utf8_bytes(
            args.first()?.as_str()?,
        )),
        Stdlib::ScalarToUtf16 => {
            let s = args.first()?.as_str()?;
            let idx = match args.get(1)? {
                Value::Int(i) => *i,
                Value::Number(n) => *n as i64,
                _ => return None,
            };
            Value::Int(exact_plan::numeric::scalar_to_utf16(s, idx))
        }
        Stdlib::Utf16ToScalar => {
            let s = args.first()?.as_str()?;
            let idx = match args.get(1)? {
                Value::Int(i) => *i,
                Value::Number(n) => *n as i64,
                _ => return None,
            };
            Value::Int(exact_plan::numeric::utf16_to_scalar(s, idx))
        }
        Stdlib::SliceScalars => {
            let s = args.first()?.as_str()?;
            let start = match args.get(1)? {
                Value::Int(i) => *i,
                Value::Number(n) => *n as i64,
                _ => return None,
            };
            let end = match args.get(2)? {
                Value::Int(i) => *i,
                Value::Number(n) => *n as i64,
                _ => return None,
            };
            Value::str(exact_plan::numeric::slice_scalars(s, start, end))
        }
        Stdlib::Clamp => match (args.first()?, args.get(1)?, args.get(2)?) {
            (Value::Int(v), Value::Int(lo), Value::Int(hi)) if lo <= hi => {
                Value::Int((*v).clamp(*lo, *hi))
            }
            (Value::Float(v), Value::Float(lo), Value::Float(hi)) if lo <= hi => {
                let c = exact_plan::numeric::canonical_f64((*v).clamp(*lo, *hi))?;
                Value::Float(c)
            }
            (Value::Number(v), Value::Number(lo), Value::Number(hi))
                if v.is_finite() && lo.is_finite() && hi.is_finite() && lo <= hi =>
            {
                Value::Number((*v).clamp(*lo, *hi))
            }
            _ => return None,
        },
        Stdlib::ListLength => match args.first()? {
            Value::List(items) => Value::Int(items.len() as i64),
            _ => return None,
        },
    })
}

pub use crate::lists::JoinError;

/// `join(list, separator)` (LLP 1017.003 D4): [`crate::lists::join_into`]'s text as a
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
    let v = assembled(|out| result = crate::lists::join_into(items, separator, limit, out));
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
            (Value::Int(i), None) => i.to_string(),
            (Value::Float(n), None) => format_number(if *n == 0.0 { 0.0 } else { *n }),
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
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(n) if n.is_finite() => push_number(if *n == 0.0 { 0.0 } else { *n }, out),
        Value::Number(_) | Value::Float(_) => out.push_str("null"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_props_carry_strings_drop_none_and_escape_as_json() {
        let pairs = [
            Value::str("a"),
            Value::Number(1.5),
            Value::str("b"),
            Value::Option(None),
            Value::str("c"),
            Value::some(Value::Bool(true)),
            Value::str("d"),
            Value::str("q\"\\\t\u{1}"),
        ];
        assert_eq!(
            native_props(&pairs).unwrap(),
            r#"{"a":"1.5","c":"true","d":"q\"\\\t\u0001"}"#
        );
        assert_eq!(native_props(&[Value::str("x"), Value::list(vec![])]), None);
    }

    #[test]
    fn to_string_uses_javascript_decimal_and_exponent_boundaries() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        for (value, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1e-7, "1e-7"),
            (-1e-7, "-1e-7"),
            (1e-6, "0.000001"),
            (-1e-6, "-0.000001"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (-1e21, "-1e+21"),
            (1.234e22, "1.234e+22"),
            (f64::MIN_POSITIVE, "2.2250738585072014e-308"),
        ] {
            assert_eq!(
                call(
                    Stdlib::ToString,
                    &[Value::Number(value)],
                    0.0,
                    &plan,
                    None,
                    None,
                    None
                ),
                Ok(Value::str(expected)),
                "{value}"
            );
        }
    }

    #[test]
    fn a_number_in_the_decimal_range_is_shortest_text() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            state.wrapping_mul(0x2545_f491_4f6c_dd1d)
        };
        let mut values = vec![1.0, -1.5, 0.1 + 0.2, 1e-6, 123_456.789, 9.999e20];
        values.extend((0..10_000).map(|_| (next() % 10_000_000) as f64 / 1000.0));
        values.extend((0..10_000).map(|_| f64::from_bits(next())));
        for n in values {
            if n != 0.0 && n.is_finite() && (1e-6..1e21).contains(&n.abs()) {
                // Rust's shortest text, but for a tie between two shortest
                // forms, where JavaScript takes the even one: as short, and
                // it reads back as `n`.
                let (ours, rust) = (format_number(n), exact_num::Shortest(n).to_string());
                if ours != rust {
                    assert_eq!(ours.len(), rust.len(), "{n:e}");
                    assert_eq!(ours.parse::<f64>(), Ok(n), "{n:e}");
                }
            }
        }
    }

    #[test]
    fn a_tie_between_two_shortest_forms_takes_the_even_one_as_javascript_does() {
        // Each is exactly halfway between two 17-digit decimals that both
        // read back as it; JavaScript (and the Lean semantics) print the even.
        for (bits, js) in [
            (0x4314_e17f_1d0f_1d8d_u64, "1469358899709795.2"),
            (0x42bc_bf5b_965b_6990, "31608200911721.562"),
            (0xc2e6_a575_0d63_7d24, "-199199113812969.12"),
        ] {
            assert_eq!(format_number(f64::from_bits(bits)), js);
        }
        assert_eq!(format_number(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(
            format_number(123456789012345680000.0),
            "123456789012345680000"
        );
    }

    #[test]
    fn non_finite_numbers_print_as_javascript_prints_them() {
        assert_eq!(format_number(f64::INFINITY), "Infinity");
        assert_eq!(format_number(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(format_number(f64::NAN), "NaN");
    }

    #[test]
    fn length_counts_utf16_code_units_as_the_web_does() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        for (text, expected) in [
            ("", 0.0),
            ("abc", 3.0),
            ("é", 1.0),
            ("😀", 2.0),
            ("a👍🏽", 5.0),
        ] {
            assert_eq!(
                call(
                    Stdlib::Length,
                    &[Value::str(text)],
                    0.0,
                    &plan,
                    None,
                    None,
                    None
                ),
                Ok(Value::Number(expected)),
                "{text}"
            );
        }
    }
    /// An encoding one byte past `MAX_STRING` traps, after the route
    /// segment's own refusal of `""` (LLP 1090 D6).
    #[test]
    fn the_encoders_trap_one_byte_past_the_longest_string() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        let encode = |f, text: &str| call(f, &[Value::str(text)], 0.0, &plan, None, None, None);
        let max = crate::vm::MAX_STRING;
        for f in [Stdlib::EncodeURIComponent, Stdlib::EncodeRouteSegment] {
            // A space encodes to `%20`: three bytes.
            let fits = "a".repeat(max - 3) + " ";
            assert!(encode(f, &fits).is_ok_and(|v| v.as_str().map(str::len) == Some(max)));
            let over = "a".repeat(max - 2) + " ";
            assert_eq!(encode(f, &over), Err(CallError::StringTooLong));
        }
        assert_eq!(
            encode(Stdlib::EncodeRouteSegment, ""),
            Err(CallError::TypeMismatch)
        );
    }

    #[test]
    fn at_answers_what_javascript_answers() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        let xs = Value::list(vec![Value::str("a"), Value::str("b"), Value::str("c")]);
        let at = |i: f64| {
            call(
                Stdlib::At,
                &[xs.clone(), Value::Number(i)],
                0.0,
                &plan,
                None,
                None,
                None,
            )
        };
        // `["a","b","c"].at(i)` in Bun, undefined as `none`.
        for (i, expected) in [
            (0.0, Some("a")),
            (2.0, Some("c")),
            (3.0, None),
            (-1.0, Some("c")),
            (-3.0, Some("a")),
            (-4.0, None),
            (1.9, Some("b")),
            (-0.5, Some("a")),
            (-1.5, Some("c")),
            (f64::NAN, Some("a")),
            (f64::INFINITY, None),
            (f64::NEG_INFINITY, None),
        ] {
            let want = expected.map_or(Value::Option(None), |s| Value::some(Value::str(s)));
            assert_eq!(at(i), Ok(want), "at({i})");
        }
        let empty = Value::list(vec![]);
        assert_eq!(
            call(
                Stdlib::At,
                &[empty, Value::Number(0.0)],
                0.0,
                &plan,
                None,
                None,
                None
            ),
            Ok(Value::Option(None))
        );
    }
    #[test]
    fn includes_starts_with_and_ends_with_answer_as_javascript_does() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        let search = |f: Stdlib, args: &[Value]| call(f, args, 0.0, &plan, None, None, None);
        let strs = |a: &str, b: &str| [Value::str(a), Value::str(b)];
        // (haystack, needle, includes, startsWith, endsWith), from Bun.
        for (s, t, inc, start, end) in [
            ("", "", true, true, true),
            ("21", "", true, true, true),
            ("21", "1", true, false, true),
            ("12", "1", true, true, false),
            ("12", "12", true, true, true),
            ("1", "12", false, false, false),
            ("todo.md", ".md", true, false, true),
            ("build log", "o", true, false, false),
            ("build log", "O", false, false, false),
            (" heading2 ", " heading2 ", true, true, true),
            ("😀é", "é", true, false, true),
            ("😀é", "😀", true, true, false),
            ("😀é", "\u{301}", false, false, false),
        ] {
            let args = strs(s, t);
            assert_eq!(
                search(Stdlib::Includes, &args),
                Ok(Value::Bool(inc)),
                "{s:?}.includes({t:?})"
            );
            assert_eq!(
                search(Stdlib::StartsWith, &args),
                Ok(Value::Bool(start)),
                "{s:?}.startsWith({t:?})"
            );
            assert_eq!(
                search(Stdlib::EndsWith, &args),
                Ok(Value::Bool(end)),
                "{s:?}.endsWith({t:?})"
            );
        }
        // Text longer than the inline form, so both text forms are searched.
        let long = strs("a sentence longer than fourteen bytes", "fourteen bytes");
        assert_eq!(search(Stdlib::Includes, &long), Ok(Value::Bool(true)));
        assert_eq!(search(Stdlib::EndsWith, &long), Ok(Value::Bool(true)));
        assert_eq!(search(Stdlib::StartsWith, &long), Ok(Value::Bool(false)));
        // Anything but two strings is a type mismatch, never a coercion.
        for f in [Stdlib::Includes, Stdlib::StartsWith, Stdlib::EndsWith] {
            assert_eq!(
                search(f, &[Value::Number(12.0), Value::str("1")]),
                Err(CallError::TypeMismatch)
            );
            assert_eq!(
                search(f, &[Value::str("12"), Value::Number(1.0)]),
                Err(CallError::TypeMismatch)
            );
            assert_eq!(
                search(f, &[Value::list(vec![Value::str("12")]), Value::str("12")]),
                Err(CallError::TypeMismatch)
            );
            assert_eq!(search(f, &[Value::str("12")]), Err(CallError::TypeMismatch));
        }
    }

    #[test]
    fn trim_strips_what_javascript_strips() {
        let plan = exact_plan::builder::PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1)
            .finish()
            .unwrap();
        let trim = |text: &str| {
            call(
                Stdlib::Trim,
                &[Value::str(text)],
                0.0,
                &plan,
                None,
                None,
                None,
            )
        };
        // Every code point `(c + "x").trim() === "x"` holds for, from Bun.
        let js = "\u{9}\u{a}\u{b}\u{c}\u{d}\u{20}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
        assert_eq!(js.chars().count(), 25);
        for c in js.chars() {
            assert_eq!(
                trim(&format!("{c}x{c}")),
                Ok(Value::str("x")),
                "{:x}",
                c as u32
            );
        }
        assert_eq!(trim(js), Ok(Value::str("")));
        for (text, expected) in [
            ("", ""),
            (" a b ", "a b"),
            ("\u{85}x\u{85}", "\u{85}x\u{85}"),
            ("\u{200b}x\u{180e}", "\u{200b}x\u{180e}"),
            ("\u{feff}😀\u{3000}", "😀"),
        ] {
            assert_eq!(trim(text), Ok(Value::str(expected)), "{text:?}");
        }
        // Nothing to strip: the same string, not a copy.
        let s = Value::str("kept text longer than fourteen bytes");
        let Ok(out) = call(
            Stdlib::Trim,
            std::slice::from_ref(&s),
            0.0,
            &plan,
            None,
            None,
            None,
        ) else {
            panic!("trim answers a string");
        };
        assert!(Value::same_str(&s, &out));
    }

    /// LLP 1102 §3.1–§3.4: the same cases as host/web/tests/js-runtime.test.mjs's
    /// over roster.js, whose oracle is `Number`, `Math.round` and `Math.ceil`.
    #[test]
    fn number_and_date_reads_are_javascript_s() {
        let bits = |x: Option<f64>| x.map(f64::to_bits);
        for (text, want) in [
            (" 12.5 ", Some(12.5)),
            ("-3", Some(-3.0)),
            ("+.5", Some(0.5)),
            ("5.", Some(5.0)),
            ("5.e3", Some(5000.0)),
            ("1E-2", Some(0.01)),
            ("00012", Some(12.0)),
            ("-0", Some(-0.0)),
            ("0e999999999999", Some(0.0)),
            ("\u{a0}\t7\n", Some(7.0)),
            ("\u{feff}8", Some(8.0)),
            ("9007199254740993", Some(9007199254740992.0)),
            ("1.7976931348623157e308", Some(f64::MAX)),
            ("2.4703282292062328e-324", Some(5e-324)),
            ("1.7976931348623159e308", None),
            ("2.4703282292062327e-324", None),
            ("1e-400", None),
            ("1e999999999999", None),
            ("", None),
            (".", None),
            ("+", None),
            ("1e", None),
            ("1e+", None),
            (".e1", None),
            ("12px", None),
            ("0x1F", None),
            ("1_000", None),
            ("Infinity", None),
            ("NaN", None),
            ("1 2", None),
            ("1,5", None),
            ("\u{85}9", None),
            ("\u{661}", None),
            // Past `exact_num`'s exponent reach: read short.
            (&format!("0.{}1e655360", "0".repeat(65_535)), None),
            (&format!("0.{}1e70300", "0".repeat(70_000)), Some(1e299)),
            (
                &format!("-{}e-65630", "1".repeat(65_536)),
                Some(-1.1111111111111112e-95),
            ),
            (&format!("{}e-1000", "0".repeat(70_000)), Some(0.0)),
            (&format!("1{}", "0".repeat(400)), None),
            (&format!("1{}e-655360", "0".repeat(65_535)), None),
        ] {
            assert_eq!(bits(parse_number(text)), bits(want), "{text:?}");
        }
        for (x, want) in [
            (2.5, 3.0),
            (-2.5, -2.0),
            (-1.5, -1.0),
            (0.49999999999999994, 0.0),
            (-0.4, -0.0),
            (-0.5, -0.0),
            (-0.0, -0.0),
            (4503599627370495.5, 4503599627370496.0),
            (-4503599627370495.5, -4503599627370495.0),
            (f64::INFINITY, f64::INFINITY),
        ] {
            assert_eq!(js_round(x).to_bits(), f64::to_bits(want), "round({x})");
        }
        assert!(js_round(f64::NAN).is_nan());
        let (nan, inf) = (f64::NAN, f64::INFINITY);
        for (a, b, max, min) in [
            (3.0, 7.0, 7.0, 3.0),
            (0.0, -0.0, 0.0, -0.0),
            (-0.0, 0.0, 0.0, -0.0),
            (-0.0, -0.0, -0.0, -0.0),
            (inf, 5.0, inf, 5.0),
            (-inf, 5.0, 5.0, -inf),
            (nan, 1.0, nan, nan),
            (1.0, nan, nan, nan),
            (nan, inf, nan, nan),
        ] {
            assert_eq!(bits(Some(js_max(a, b))), bits(Some(max)), "max({a}, {b})");
            assert_eq!(bits(Some(js_min(a, b))), bits(Some(min)), "min({a}, {b})");
        }
        for (from, to, years, months) in [
            ("1990-06-15", "2026-06-14", Some(35), Some(431)),
            ("1990-06-15", "2026-06-15", Some(36), Some(432)),
            ("2024-02-29", "2025-02-28", Some(0), Some(11)),
            ("2024-02-29", "2025-03-01", Some(1), Some(12)),
            ("2024-01-31", "2024-02-29", Some(0), Some(0)),
            ("2024-01-31", "2024-03-01", Some(0), Some(1)),
            ("2026-06-14", "1990-06-15", Some(-35), Some(-431)),
            ("2024-03-01", "2024-01-31", Some(0), Some(-1)),
            ("2024-05-05", "2024-05-05", Some(0), Some(0)),
            // A reversed zero is +0 on the JS target too (`n && sign * n`).
            ("2024-02-29", "2024-01-31", Some(0), Some(0)),
            ("0000-02-29", "9999-12-31", Some(9999), Some(119_998)),
            ("2025-02-29", "2026-01-01", None, None),
            ("2024-13-01", "2026-01-01", None, None),
            ("2024-1-01", "2026-01-01", None, None),
            ("2024-01-01", " 2026-01-01", None, None),
        ] {
            assert_eq!(calendar_diff(from, to, false), years, "years {from} {to}");
            assert_eq!(calendar_diff(from, to, true), months, "months {from} {to}");
        }
    }
}
