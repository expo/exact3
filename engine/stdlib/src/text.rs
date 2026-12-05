//! Text the roster reads as JavaScript does: the whitespace `trim` strips, and the
//! bounded case mappings of `toLowerCase` and `toUpperCase`.
use alloc::string::String;

/// ECMA-262's WhiteSpace and LineTerminator: what `String.prototype.trim`
/// strips. Not Rust's `White_Space`, which adds U+0085 and drops U+FEFF.
/// @ref LLP 1054.000.005 D1
#[inline]
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// The web's `String.length` (and `maxlength`): UTF-16 code units.
#[inline]
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `String.prototype.trim`: `text` without its leading and trailing [`is_js_space`].
#[inline]
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// JavaScript's `toLowerCase` (Unicode's default mapping with final
/// sigma, no language tailoring), or `None` when the result would pass
/// `max_bytes` of UTF-8 (LLP 1088 D2). A preflight counts the result first
/// without allocating — each character's mapping, expansion included
/// (`"İ"` grows from 2 bytes to 3); final sigma never changes a length, as
/// `ς` and `σ` are both 2 bytes — and only a result that fits is mapped,
/// whole, so `"ΟΣ"` is `"ος"`: no allocation passes the bound, and the
/// result is always `str::to_lowercase`'s.
pub fn lowercase_bounded(text: &str, max_bytes: usize) -> Option<String> {
    let mut bytes = 0usize;
    for c in text.chars() {
        bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if bytes > max_bytes {
            return None;
        }
    }
    Some(text.to_lowercase())
}

/// JavaScript's `toUpperCase` (Unicode's default full mapping, no language
/// tailoring: `"ß"` is `"SS"`), or `None` when the result would pass
/// `max_bytes` of UTF-8, counted first as [`lowercase_bounded`] counts.
/// Uppercasing has no context rule, so each character's count is exact.
pub fn uppercase_bounded(text: &str, max_bytes: usize) -> Option<String> {
    let mut bytes = 0usize;
    for c in text.chars() {
        bytes += c.to_uppercase().map(char::len_utf8).sum::<usize>();
        if bytes > max_bytes {
            return None;
        }
    }
    Some(text.to_uppercase())
}
