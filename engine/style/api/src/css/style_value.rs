//! Authored untyped style values and unset rules (LLP 1210.000 D1).

use crate::{StyleId, StyleMask};
use std::borrow::Cow;

/// An untyped style value from a producer that resolves rows by id — a plan
/// runner, a compiler lowering a literal, a TypeScript encoder. Exactly one
/// place turns it into a row: the generated `StyleProps::set_dynamic`.
#[derive(Debug, Clone, PartialEq)]
pub enum StyleValue<'a> {
    /// A number: dimensions in points, raw numeric rows, or colors as `0xRRGGBBAA`.
    Number(f64),
    /// CSS text borrowed while parsing; parsed rows own any text they retain.
    Text(Cow<'a, str>),
    /// A percentage, authored 0–100.
    Percent(f64),
    /// `auto`.
    Auto,
    /// Two numbers.
    Vec2(f32, f32),
}

impl StyleValue<'_> {
    /// Whether this value leaves row `style` unset — inherited, else
    /// initial — which is what clearing the row does: an empty string,
    /// `unset`, and `inherit`
    /// on an inherited row (`color: currentcolor` is `inherit`). `inherit` on
    /// any other row needs its parent's value, which no row holds, so it stays refused.
    /// An authored clear keeps its written bit; an absent binding removes it.
    pub fn unsets(&self, style: StyleId) -> bool {
        let StyleValue::Text(t) = self else {
            return false;
        };
        Self::text_unsets(t, style)
    }

    /// [`Self::unsets`] for borrowed text; dynamic bindings ask it of every changed row.
    pub fn text_unsets(t: &str, style: StyleId) -> bool {
        // A metric with no row on this platform (LLP 1115.002 D6).
        let t = super::metrics::text(t).unwrap_or(t).trim();
        t.is_empty()
            || t.eq_ignore_ascii_case("unset")
            || (t.eq_ignore_ascii_case("inherit") && StyleMask::INHERITED.has(style))
            || (t.eq_ignore_ascii_case("currentcolor") && style == StyleId::TextColor)
            // @ref LLP 1034 §8: a bound `normal` follows the surrounding
            // scheme, as leaving the row off does (CSS's own `normal` means
            // the page's schemes, which no host here has).
            || (t.eq_ignore_ascii_case("normal") && style == StyleId::ColorScheme)
    }
}
