//! Style syntax interpreted before a binding is emitted.
use super::{four_sided, tags, Attr, Expr, StyleId};

impl crate::Lowerer<'_> {
    // A gap accepts fewer units than a box length. Check each known result
    // before its branch can mount, leaving the original binding intact.
    pub(super) fn check_gap_results(
        &self,
        a: &Attr,
        check: impl Fn(&Attr) -> Result<(), super::LowerError>,
    ) -> Result<(), super::LowerError> {
        let lookup = |name: &str| self.fns.get(name).copied();
        for result in crate::components_frames::style_results(&a.value) {
            if let Some(text) = crate::keyframes::computed_string(result, &lookup) {
                let span = result.span();
                check(&Attr {
                    name: a.name.clone(),
                    value: Expr::Str(text, span),
                    span,
                    written: a.written,
                })?;
            }
        }
        Ok(())
    }
}

/// Syntax consumed before a style value can become bytecode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StyleSyntax {
    Value,
    Shorthand,
    Sides,
    FontFamily,
    Motion,
    Grid,
    IntrinsicHeight,
    ContentVisibility,
    ModePins,
    PortableKeywords,
    EnumKeywords,
}

pub(crate) fn style_syntax(target: &tags::AttrTarget) -> StyleSyntax {
    match target {
        tags::AttrTarget::Flex | tags::AttrTarget::Shorthand => StyleSyntax::Shorthand,
        tags::AttrTarget::Styles(rows) => row_syntax(rows),
        _ => StyleSyntax::Value,
    }
}

pub(super) fn row_syntax(rows: &[StyleId]) -> StyleSyntax {
    use StyleSyntax::*;
    if let &[row] = rows {
        return row_kind(row);
    }
    if four_sided(rows) {
        return Sides;
    }
    rows.iter()
        .filter_map(|&row| {
            let priority = match row_kind(row) {
                Motion => (0, Motion),
                Grid => (1, Grid),
                ContentVisibility => (2, ContentVisibility),
                PortableKeywords => (3, PortableKeywords),
                EnumKeywords => (4, EnumKeywords),
                _ if row.codec() == exact_kernel_style::StyleCodec::Enum => (4, EnumKeywords),
                _ => return None,
            };
            Some(priority)
        })
        .min_by_key(|(priority, _)| *priority)
        .map_or(Value, |(_, syntax)| syntax)
}

fn row_kind(row: StyleId) -> StyleSyntax {
    use StyleSyntax::*;
    match row {
        StyleId::FontFamily => FontFamily,
        StyleId::Transition
        | StyleId::Animation
        | StyleId::ExitAnimation
        | StyleId::LayoutTransition => Motion,
        StyleId::GridTemplateColumns | StyleId::GridTemplateRows => Grid,
        StyleId::ContainIntrinsicHeight => IntrinsicHeight,
        StyleId::ContentVisibility => ContentVisibility,
        StyleId::Mode => ModePins,
        StyleId::Resize | StyleId::UserSelect => PortableKeywords,
        _ if row.codec() == exact_kernel_style::StyleCodec::Enum => EnumKeywords,
        _ => Value,
    }
}

/// A grid track list with each length token it names written as the token's
/// value (`minmax(card-min-width, 1fr)`, the loader having written
/// `var(--card-min-width)` as the name), as a browser substitutes `var()` before
/// it parses the tracks (CSS Variables 1 §3). Only a token with one value in
/// every app mode is written in; the kernel's track parser refuses any other.
pub(crate) fn grid_tokens(cx: &crate::cx::LowerCx, a: &Attr) -> Option<Attr> {
    fn write(cx: &crate::cx::LowerCx, e: &mut Expr, changed: &mut bool) {
        match e {
            Expr::Str(text, _) => {
                let mut out = String::with_capacity(text.len());
                let mut rest = text.as_str();
                while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic()) {
                    let (before, word) = rest.split_at(start);
                    let end = word
                        .find(|c: char| {
                            !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                        })
                        .unwrap_or(word.len());
                    // A word that follows a digit is the number's unit (`1fr`, `9.5rem`).
                    let unit = before.ends_with(|c: char| c.is_ascii_digit() || c == '.');
                    out.push_str(before);
                    match crate::theme::measure_written(cx, &word[..end]).filter(|_| !unit) {
                        Some((exact_forma::Kind::Length, values)) if values.len() == 1 => {
                            out.push_str(&values[0]);
                            *changed = true;
                        }
                        _ => out.push_str(&word[..end]),
                    }
                    rest = &word[end..];
                }
                out.push_str(rest);
                *text = out;
            }
            Expr::Ternary(_, yes, no, _)
            | Expr::Match {
                some: yes,
                none: no,
                ..
            } => {
                write(cx, yes, changed);
                write(cx, no, changed);
            }
            Expr::Let { body, .. } => write(cx, body, changed),
            _ => {}
        }
    }
    let mut out = a.clone();
    let mut changed = false;
    write(cx, &mut out.value, &mut changed);
    changed.then_some(out)
}
