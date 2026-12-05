//! The base scale (LLP 1121 stage 11 B): nine length tokens in the schema.
//! An app’s definitions win over the base. Each cell resolves its metric,
//! measurement or guideline from `kernel/tables/scale-measured.md`.
//! Every reader uses this table, including the design server. Units are px
//! without Dynamic Type scaling; terminal spacing is in cells with no radii.
//! `radius.full` uses CSS’s corner-overlap clamp to form a pill.

use super::metrics::Column;
pub use crate::schema::{ScaleCell, ScaleRow, ScaleSource, ScaleValue, SCALE};

/// radius.full's length, named once: larger than any box, so every host's
/// corner-overlap clamp (CSS Backgrounds 3 §5.5) makes it half the box's
/// smaller side, a pill; never `50%`, which is an ellipse.
pub const RADIUS_FULL: f64 = 9999.0;

/// The nine base names, in the table's order.
pub fn names() -> impl Iterator<Item = &'static str> {
    SCALE.iter().map(|r| r.name)
}

/// The base row `name` names, exactly.
pub fn row(name: &str) -> Option<&'static ScaleRow> {
    SCALE.iter().find(|r| r.name == name)
}

/// Whether `name` is a base name.
pub fn is_base(name: &str) -> bool {
    row(name).is_some()
}

/// A row's cell in a column.
pub fn cell(row: &ScaleRow, column: Column) -> ScaleCell {
    match column {
        // No web column: every web build draws the neutral look.
        Column::Web | Column::Neutral => row.neutral,
        Column::Ios => row.ios,
        Column::Mac => row.macos,
        Column::Material => row.material,
        Column::Terminal => row.terminal,
    }
}

/// Base name `name`'s value in a column.
pub fn of(name: &str, column: Column) -> Option<ScaleValue> {
    row(name).map(|r| cell(r, column).value)
}

/// A value as the CSS text a row reads, as a token's length text is:
/// `16px`, the terminal's `1ch`, radius.full's [`RADIUS_FULL`] in px.
pub fn css(value: ScaleValue) -> String {
    match value {
        ScaleValue::Px(n) => format!("{}px", exact_num::Shortest(n)),
        ScaleValue::Cells(n) => format!("{}ch", exact_num::Shortest(n)),
        ScaleValue::Full => format!("{}px", exact_num::Shortest(RADIUS_FULL)),
    }
}

/// Base name `name`'s CSS text in this process's column.
pub fn text(name: &str) -> Option<String> {
    of(name, super::metrics::column()).map(css)
}

/// The base names `expr` reads, each a whole word of it, in order, each
/// once: a length token's expression over base names the design leaves
/// unset (LLP 1121 D11, stage 12 B2), which the compiler writes with each
/// operator spaced (`calc(space.md * 2 + 4px)`).
pub fn named_in(expr: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    for word in words(expr) {
        if let Some(r) = row(word).filter(|r| !out.contains(&r.name)) {
            out.push(r.name);
        }
    }
    out
}

/// Each run of a name's or a number's characters in `text`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .filter(|w| !w.is_empty())
}

/// Whether `text` has white space outside any parentheses: a sum, which
/// a product's operand must be grouped as.
fn spaced(text: &str) -> bool {
    let mut depth = 0u32;
    text.chars().any(|c| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && c.is_whitespace()
    })
}

/// `expr` with each base name in it replaced by `base`'s text for it (one
/// with white space outside parentheses grouped in them); `None` when
/// `base` gives none for one.
pub fn substitute_with(expr: &str, mut base: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(expr.len());
    let mut rest = expr;
    while let Some(word) = words(rest).next() {
        let at = rest.find(word).expect("a word of it");
        out.push_str(&rest[..at]);
        match row(word) {
            Some(r) => {
                let text = base(r.name)?;
                match spaced(text.trim()) {
                    false => out.push_str(text.trim()),
                    true => out.push_str(&format!("({})", text.trim())),
                }
            }
            None => out.push_str(word),
        }
        rest = &rest[at + word.len()..];
    }
    out.push_str(rest);
    Some(out)
}

/// `expr` with each base name in it replaced by its length in `column`
/// (the terminal's in cells, `1ch`, which the kernel's `calc()` reads as
/// px).
pub fn substitute(expr: &str, column: Column) -> Option<String> {
    substitute_with(expr, |name| of(name, column).map(css))
}

/// A length's px as CSS math folds it (`calc(16px * 2)` is 32); `None` for
/// text that does not fold to a finite px value below [`super::relative::LARGEST`].
pub fn fold(text: &str) -> Option<f32> {
    let v = eval_math_expr(text.trim())?;
    let n = if v.is_nan() {
        0.0
    } else {
        v.clamp(-super::relative::LARGEST, super::relative::LARGEST) as f32 + 0.0
    };
    (n.is_finite() && f64::from(n.abs()) < super::relative::LARGEST).then_some(n)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathKind {
    Number,
    Length,
}

#[derive(Clone, Copy)]
struct MathVal {
    v: f64,
    kind: MathKind,
}

fn eval_math_expr(text: &str) -> Option<f64> {
    let open = text.find('(')?;
    let fn_name = text[..open].trim();
    let inner = text[open + 1..].strip_suffix(')')?;
    let out = eval_math_fn(fn_name, inner)?;
    (out.kind == MathKind::Length && out.v.is_finite()).then_some(out.v)
}

fn split_math_args(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

fn eval_math_fn(name: &str, inner: &str) -> Option<MathVal> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "calc" | "" => eval_sum(inner.trim()),
        "min" | "max" => {
            let args = split_math_args(inner);
            if args.is_empty() {
                return None;
            }
            let mut acc = eval_sum(args[0])?;
            for a in &args[1..] {
                let rhs = eval_sum(a)?;
                if rhs.kind != acc.kind {
                    return None;
                }
                acc.v = if lower == "min" {
                    acc.v.min(rhs.v)
                } else {
                    acc.v.max(rhs.v)
                };
            }
            Some(acc)
        }
        "clamp" => {
            let args = split_math_args(inner);
            if args.len() != 3 {
                return None;
            }
            let lo = eval_sum(args[0])?;
            let mid = eval_sum(args[1])?;
            let hi = eval_sum(args[2])?;
            if lo.kind != mid.kind || mid.kind != hi.kind {
                return None;
            }
            Some(MathVal {
                v: lo.v.max(mid.v.min(hi.v)),
                kind: mid.kind,
            })
        }
        _ => None,
    }
}

fn eval_sum(text: &str) -> Option<MathVal> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut parts: Vec<(char, &str)> = Vec::new();
    let mut start = 0usize;
    let mut op = '+';
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'+' | b'-'
                if depth == 0
                    && i > 0
                    && bytes[i - 1].is_ascii_whitespace()
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_whitespace) =>
            {
                parts.push((op, text[start..i].trim()));
                op = bytes[i] as char;
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push((op, text[start..].trim()));
    let mut acc = eval_product(parts[0].1)?;
    for &(sign, term) in &parts[1..] {
        let rhs = eval_product(term)?;
        if rhs.kind != acc.kind {
            return None;
        }
        acc.v = if sign == '+' {
            acc.v + rhs.v
        } else {
            acc.v - rhs.v
        };
    }
    Some(acc)
}

fn eval_product(text: &str) -> Option<MathVal> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut parts: Vec<(char, &str)> = Vec::new();
    let mut start = 0usize;
    let mut op = '*';
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'*' | b'/' if depth == 0 => {
                parts.push((op, text[start..i].trim()));
                op = b as char;
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push((op, text[start..].trim()));
    let mut acc = eval_atom(parts[0].1)?;
    for &(mul, factor) in &parts[1..] {
        let rhs = eval_atom(factor)?;
        match (mul, acc.kind, rhs.kind) {
            ('*', MathKind::Number, MathKind::Number) => acc.v *= rhs.v,
            ('*', MathKind::Length, MathKind::Number) => acc.v *= rhs.v,
            ('*', MathKind::Number, MathKind::Length) => {
                acc = MathVal {
                    v: acc.v * rhs.v,
                    kind: MathKind::Length,
                };
            }
            ('/', MathKind::Number, MathKind::Number)
            | ('/', MathKind::Length, MathKind::Number) => {
                if rhs.v == 0.0 {
                    return None;
                }
                acc.v /= rhs.v;
            }
            _ => return None,
        }
    }
    Some(acc)
}

fn eval_atom(text: &str) -> Option<MathVal> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(open) = text.find('(') {
        let inner = text[open + 1..].strip_suffix(')')?;
        return eval_math_fn(text[..open].trim(), inner);
    }
    let lower = text.to_ascii_lowercase();
    if let Some(n) = lower.strip_suffix("px") {
        let v = super::color_parse::parse_css_number(n)?;
        return Some(MathVal {
            v,
            kind: MathKind::Length,
        });
    }
    if let Some(n) = lower.strip_suffix("ch") {
        let v = super::color_parse::parse_css_number(n)?;
        return Some(MathVal {
            v: v * 8.0,
            kind: MathKind::Length,
        });
    }
    if let Some(n) = lower.strip_suffix("lh") {
        let v = super::color_parse::parse_css_number(n)?;
        return Some(MathVal {
            v: v * 16.0,
            kind: MathKind::Length,
        });
    }
    let v = super::color_parse::parse_css_number(text)?;
    Some(MathVal {
        v,
        kind: MathKind::Number,
    })
}

/// Expression `expr`'s px in `column`: what that column's host reads.
pub fn evaluate(expr: &str, column: Column) -> Option<f32> {
    fold(&substitute(expr, column)?)
}

/// Whether a shadow's item is a length, as [`fold_lengths`] and the JS
/// target read one (LLP 1121 stage 12 B3): px (`4px`, unitless `0`), a bare
/// base name, or a `calc()`, `min()`, `max()` or `clamp()`, in any case.
/// Any other function, a colour's, is none, whatever its words.
pub fn is_length_item(item: &str) -> bool {
    match item.split_once('(') {
        Some((f, _)) => ["calc", "min", "max", "clamp"]
            .iter()
            .any(|m| f.eq_ignore_ascii_case(m)),
        None => {
            item == "0"
                || is_base(item)
                || item
                    .strip_suffix("px")
                    .is_some_and(|n| exact_num::parse_f64(n).is_ok())
        }
    }
}

/// A shadow's text with each length over base names folded to px (LLP 1121
/// stage 12 B3): split at white space and commas outside parentheses, an
/// item naming a base is substituted through `base` ([`substitute_with`])
/// and folded by the kernel's `calc()` ([`fold`]) to `<px>px`, when it is
/// a bare word or a `calc()`, `min()`, `max()` or `clamp()`; every other
/// item (px, `inset`, any other function, a colour's) and every separator is
/// kept byte for byte, so the row's codec reads the text as a literal's.
/// `None` when `base` gives none for a base, or an item doesn't fold.
pub fn fold_lengths(text: &str, mut base: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut item = |part: &str, out: &mut String| -> Option<()> {
        // Only a length folds ([`is_length_item`]). Any other item (a
        // colour, a platform colour whose asset is named `space.md`) is
        // kept whole, whatever its words, a base name inside one the
        // codec's to refuse.
        if !is_length_item(part) || named_in(part).is_empty() {
            out.push_str(part);
            return Some(());
        }
        // A bare base name is no math function: `calc()` makes it one.
        let px = fold(&format!("calc({})", substitute_with(part, &mut base)?))?;
        out.push_str(&format!("{}px", exact_num::Shortest32(px)));
        Some(())
    };
    let (mut depth, mut start) = (0u32, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && (c.is_whitespace() || c == ',') => {
                item(&text[start..i], &mut out)?;
                out.push(c);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    item(&text[start..], &mut out)?;
    Some(out)
}

/// The table's columns, by the name a reader of the table keys it by (stage
/// 10 D's `describe`, `resolve` and `explain`). `Column::Web` reads the
/// neutral one ([`cell`]).
pub const COLUMNS: [(&str, Column); 5] = [
    ("ios", Column::Ios),
    ("mac", Column::Mac),
    ("neutral", Column::Neutral),
    ("material", Column::Material),
    ("terminal", Column::Terminal),
];

/// The scale column a shipped target reads: Apple's
/// phones and their kin iOS's, the Mac's own, the web and Linux the neutral
/// look's (D17), Android's reader Material's, the terminal its cells. The
/// design server sends it (`describe`'s `targets`), so no client keeps a map.
pub fn column_for(target: &str) -> Option<&'static str> {
    Some(match target {
        "ios" | "tvos" | "visionos" | "watchos" => "ios",
        "macos" | "mac" => "mac",
        "web" | "linux" | "windows" => "neutral",
        "android" => "material",
        "terminal" => "terminal",
        _ => return None,
    })
}

/// A cell's source as words: `metric grouped-row-gap`, `stretch of
/// grouped-label-inset: <why>`, `measured <id>`, `guideline <id>`, `full`,
/// `terminal cells`.
pub fn source(cell: ScaleCell) -> String {
    match cell.source {
        ScaleSource::Metric(m) => format!("metric {m}"),
        ScaleSource::Stretch { metric, why } => format!("stretch of {metric}: {why}"),
        ScaleSource::Measured(id) => format!("measured {id}"),
        ScaleSource::Guideline(id) => format!("guideline {id}"),
        ScaleSource::Full => "full".into(),
        ScaleSource::Terminal => "terminal cells".into(),
    }
}
