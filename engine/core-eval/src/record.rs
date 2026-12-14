#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::Value;

/// A value as the current engine's record writes it: records positional, an integral
/// number under 10^15 as an integer and any other as its shortest decimal, and only `"`,
/// `\`, and control bytes escaped.
pub fn untyped(value: &Value, out: &mut String) {
    use exact_num::Piece;
    match value {
        Value::Number(n) if !n.is_finite() => out.push_str("null"),
        Value::Number(n) if n.abs() < 1e15 && *n == (*n as i64) as f64 => (*n as i64).push_to(out),
        Value::Number(n) => exact_num::Shortest(*n).push_to(out),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        s @ exact_plan::str_value!() => quote(s.text(), out),
        Value::Unit | Value::Option(None) => out.push_str("null"),
        Value::Option(Some(v)) => untyped(v, out),
        Value::List(values) | Value::Record(values) => {
            out.push('[');
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                untyped(v, out);
            }
            out.push(']');
        }
    }
}

pub(super) fn quote(s: &str, out: &mut String) {
    use core::fmt::Write;

    out.push('"');
    let mut start = 0;
    // A block can end inside a character. Skip bytes and slice only at escapes.
    let (blocks, _) = s.as_bytes().as_chunks::<8>();
    let prefix = 8 * blocks
        .iter()
        .take_while(|block| !needs_escape(block))
        .count();
    for (offset, &byte) in s.as_bytes()[prefix..].iter().enumerate() {
        let i = prefix + offset;
        if byte >= b' ' && byte != b'"' && byte != b'\\' {
            continue;
        }
        // Only ASCII bytes need escaping, so the spans on either side are valid UTF-8.
        out.push_str(&s[start..i]);
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => write!(out, "\\u{byte:04x}").unwrap(),
        }
        start = i + 1;
    }
    out.push_str(&s[start..]);
    out.push('"');
}

/// Subtract in all eight bytes at once. For ASCII, the high bit is
/// set on underflow. A borrow into another byte already means a hit.
/// XOR with an ASCII byte leaves the high bits unchanged.
fn needs_escape(bytes: &[u8; 8]) -> bool {
    let word = u64::from_ne_bytes(*bytes);
    let ones = u64::from_ne_bytes([1; 8]);
    let controls = word.wrapping_sub(u64::from_ne_bytes([b' '; 8]));
    let quotes = (word ^ u64::from_ne_bytes([b'"'; 8])).wrapping_sub(ones);
    let slashes = (word ^ u64::from_ne_bytes([b'\\'; 8])).wrapping_sub(ones);
    (controls | quotes | slashes) & !word & u64::from_ne_bytes([0x80; 8]) != 0
}
