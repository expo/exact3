//! Pure `#![no_std]` + `alloc` fetch URL/header template expansion (LLP 1162.001 D1, LLP 1210.000 D1).

use crate::prelude::*;
use crate::Value;

/// Format a finite plan number as JavaScript `String(n)`.
fn push_js_number(n: f64, out: &mut String) {
    if n.is_nan() {
        out.push_str("NaN");
    } else if n == f64::INFINITY {
        out.push_str("Infinity");
    } else if n == f64::NEG_INFINITY {
        out.push_str("-Infinity");
    } else if n == 0.0 {
        out.push('0');
    } else {
        exact_num::push_text!(out, "{}", exact_num::Shortest(n));
    }
}

/// An argument as text: a string as it is, a number as JavaScript's
/// `String(n)` writes it, a bool `true` or `false`.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => {
            let mut out = String::new();
            push_js_number(*n, &mut out);
            Some(out)
        }
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.into()),
        v => v.as_str().map(str::to_string),
    }
}

/// RFC 6570 §3.2.2's simple string expansion: every byte of the UTF-8 text
/// but RFC 3986's unreserved characters (`A–Z a–z 0–9 -. _ ~`), as `%XX`.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(b >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(b & 15)]));
        }
    }
    out
}

/// What fills a template: a parameter's argument, or a kept secret.
pub enum Part<'a> {
    /// The parameter `name`.
    Param(&'a str),
    /// The kept secret `name` (`{secret:name}`).
    Secret(&'a str),
}

/// `template` with each `{…}` replaced by what `fill` gives for it; `None`
/// when `fill` gives nothing. The compiler checked the braces.
pub fn expand(template: &str, mut fill: impl FnMut(Part<'_>) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}')? + open;
        let inner = &rest[open + 1..close];
        let part = match inner.strip_prefix("secret:") {
            Some(name) => Part::Secret(name),
            None => Part::Param(inner),
        };
        out.push_str(&fill(part)?);
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The argument of parameter `name` as text, by position in `names`.
pub fn argument(names: &[&str], args: &[Value], name: &str) -> Option<String> {
    let i = names.iter().position(|n| *n == name)?;
    text(args.get(i)?)
}
