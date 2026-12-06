//! Validation and wire lowering for web containment styles
//! (`content-visibility` and `contain-intrinsic-height`).
use crate::{err, values, LowerError};
use contract_syntax::{Expr, Span};
use exact_kernel::{StyleId, StyleProps, StyleValue};

const WS: [char; 5] = ['\t', '\n', '\u{c}', '\r', ' '];

fn is_css_wide_refused(s: &str) -> bool {
    s.eq_ignore_ascii_case("inherit")
        || s.eq_ignore_ascii_case("initial")
        || s.eq_ignore_ascii_case("revert")
        || s.eq_ignore_ascii_case("revert-layer")
}

/// `content-visibility` accepts literal keywords (`"visible"`, `"auto"`, `"unset"`)
/// or a choice of literals so `"hidden"` can always be refused at compile time.
pub(crate) fn check_content_visibility(
    value: &Expr,
    name: &str,
    attr_span: Span,
) -> Result<(), LowerError> {
    fn check(e: &Expr, name: &str, span: Span) -> Result<(), LowerError> {
        match e {
            Expr::Str(raw, _) => {
                let trimmed = raw.trim_matches(WS);
                if trimmed.eq_ignore_ascii_case("hidden") {
                    return err(
                        "lower-attr-value",
                        format!(
                            "`{name}=\"{trimmed}\"` is not implemented: it removes content from find-in-page and the accessibility tree. Write one of visible, auto"
                        ),
                        span,
                    );
                }
                if is_css_wide_refused(trimmed) {
                    return err(
                        "lower-attr-value",
                        format!(
                            "`{name}=\"{raw}\"`: `{name}` does not take CSS-wide keywords like `{trimmed}` here; write `visible` or `auto`"
                        ),
                        span,
                    );
                }
                Ok(())
            }
            Expr::None(_) => Ok(()),
            Expr::Ternary(_, yes, no, _) => {
                check(yes, name, yes.span())?;
                check(no, name, no.span())
            }
            Expr::Match { some, none, .. } => {
                check(some, name, some.span())?;
                check(none, name, none.span())
            }
            Expr::Let { body, .. } => check(body, name, body.span()),
            _ => err(
                "lower-attr-value",
                format!(
                    "`{name}` takes a literal `\"visible\"` or `\"auto\"` (or a choice of literals); non-literal expressions are not supported"
                ),
                span,
            ),
        }
    }
    check(value, name, attr_span)
}

/// Validate one leaf expression of authored `contain-intrinsic-height`
/// (`none | auto <n>px | unset`). Called from `values::style_value` after
/// common style checks (metrics, `--exact-`, `renamed_token`, theme tokens).
pub(crate) fn check_contain_intrinsic_height_leaf(
    value: &Expr,
    name: &str,
    span: Span,
) -> Result<(), LowerError> {
    rewrite_leaf(value, name, span).map(|_| ())
}

/// Validate authored `contain-intrinsic-height` (`none | auto <n>px`) and
/// lower to its wire `dimension` spelling (`none` -> `"auto"`, `auto <n>px` -> `<n>px`).
pub(crate) fn contain_intrinsic_height_wire(
    value: &Expr,
    name: &str,
    attr_span: Span,
) -> Result<Expr, LowerError> {
    rewrite(value, name, attr_span)
}

fn rewrite(e: &Expr, name: &str, span: Span) -> Result<Expr, LowerError> {
    match e {
        Expr::Ternary(cond, yes, no, s) => Ok(Expr::Ternary(
            cond.clone(),
            Box::new(rewrite(yes, name, yes.span())?),
            Box::new(rewrite(no, name, no.span())?),
            *s,
        )),
        Expr::Match {
            subject,
            var,
            some,
            none,
            span: s,
        } => Ok(Expr::Match {
            subject: subject.clone(),
            var: var.clone(),
            some: Box::new(rewrite(some, name, some.span())?),
            none: Box::new(rewrite(none, name, none.span())?),
            span: *s,
        }),
        Expr::Let {
            name: binding,
            value,
            body,
            authored,
            pat,
            span: s,
        } => Ok(Expr::Let {
            name: binding.clone(),
            value: value.clone(),
            body: Box::new(rewrite(body, name, body.span())?),
            authored: *authored,
            pat: pat.clone(),
            span: *s,
        }),
        leaf => rewrite_leaf(leaf, name, span),
    }
}

fn rewrite_leaf(e: &Expr, name: &str, span: Span) -> Result<Expr, LowerError> {
    match e {
        Expr::None(s) => Ok(Expr::None(*s)),
        Expr::Bool(b, _) => err(
            "lower-attr-value",
            format!("`{name}={b}` — a style value is a string (`\"none\"` or `\"auto <n>px\"`), not a bool"),
            span,
        ),
        other if values::numeric_literal(other).is_some() => {
            let n = values::numeric_literal(other).unwrap();
            if n < 0.0 {
                err(
                    "lower-attr-value",
                    format!(
                        "`{name}={n}`: write `none` or `auto <n>px` with a non-negative pixel length"
                    ),
                    span,
                )
            } else {
                err(
                    "lower-attr-value",
                    format!(
                        "`{name}={n}`: write `auto {n}px` (`auto <n>px`) or `none`; without `auto` a browser forgets a row's real height and a reloaded page restores its scroll position wrongly"
                    ),
                    span,
                )
            }
        }
        Expr::Str(raw, s) => rewrite_str(raw, *s, name, span),
        _ => err(
            "lower-attr-value",
            format!(
                "`{name}` takes a literal `none` or `auto <n>px` (or a choice of literals); non-literal expressions are not supported"
            ),
            span,
        ),
    }
}

fn rewrite_str(raw: &str, expr_span: Span, name: &str, span: Span) -> Result<Expr, LowerError> {
    let trimmed = raw.trim_matches(WS);
    if trimmed.is_empty() {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"` is empty: expected `none` or `auto <n>px` (for example `\"auto 36px\"`)"
            ),
            span,
        );
    }
    if trimmed.eq_ignore_ascii_case("unset") {
        return Ok(Expr::Str("unset".into(), expr_span));
    }
    if is_css_wide_refused(trimmed) {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"`: `{name}` does not take CSS-wide keywords like `{trimmed}` here; write `none` or `auto <n>px`"
            ),
            span,
        );
    }
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(Expr::Str("auto".into(), expr_span));
    }
    if trimmed.eq_ignore_ascii_case("auto") {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"`: write `auto <n>px` (for example `\"auto 36px\"`) or `none`; `auto` alone needs a pixel fallback height"
            ),
            span,
        );
    }
    if let Some(rest) = strip_auto_prefix(trimmed) {
        if rest.is_empty()
            || rest.eq_ignore_ascii_case("auto")
            || rest.eq_ignore_ascii_case("none")
            || rest.eq_ignore_ascii_case("unset")
            || is_css_wide_refused(rest)
        {
            return err(
                "lower-attr-value",
                format!(
                    "`{name}=\"{raw}\"`: expected a non-negative pixel length after `auto` (`auto <n>px`, for example `\"auto 36px\"`), or `none`"
                ),
                span,
            );
        }
        if has_top_level_whitespace(rest) {
            return err(
                "lower-attr-value",
                format!(
                    "`{name}=\"{raw}\"`: write one value, `none` or `auto <n>px`; no two-value spelling is admitted"
                ),
                span,
            );
        }
        return match parse_px_length(rest) {
            Ok(wire_px) => Ok(Expr::Str(wire_px, expr_span)),
            Err(why) => err(
                "lower-attr-value",
                format!("`{name}=\"{raw}\"`: {why}"),
                span,
            ),
        };
    }
    if has_top_level_whitespace(trimmed) {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"`: write one value, `none` or `auto <n>px`; no two-value spelling is admitted"
            ),
            span,
        );
    }
    if parse_px_length(trimmed).is_ok() {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"`: write `auto {trimmed}` (`auto <n>px`) or `none`; without `auto` a browser forgets a row's real height and a reloaded page restores its scroll position wrongly"
            ),
            span,
        );
    }
    if is_other_length(trimmed) {
        return err(
            "lower-attr-value",
            format!(
                "`{name}=\"{raw}\"`: write `auto <n>px` or `none`; without `auto` a browser forgets a row's real height and a reloaded page restores its scroll position wrongly, and only pixel lengths are admitted"
            ),
            span,
        );
    }
    err(
        "lower-attr-value",
        format!(
            "`{name}=\"{raw}\"` is not a valid `{name}`: expected `none` or `auto <n>px` (for example `\"auto 36px\"`)"
        ),
        span,
    )
}

fn strip_auto_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"auto"))
        && bytes.get(4).is_some_and(u8::is_ascii_whitespace)
    {
        s.get(4..).map(|rest| rest.trim_matches(WS))
    } else {
        None
    }
}

fn has_top_level_whitespace(s: &str) -> bool {
    let mut depth = 0u32;
    for b in s.bytes() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            c if depth == 0 && c.is_ascii_whitespace() => return true,
            _ => {}
        }
    }
    false
}

/// Admit only `<number>px` (non-negative, finite) so font-relative and other
/// units are never silently resolved to fixed pixels by the dimension codec.
fn parse_px_length(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    if let Some(num) = lower.strip_suffix("px") {
        if crate::intersect::css_number(num) {
            if let Ok(n) = num.parse::<f64>() {
                if n.is_finite() && (n as f32).is_finite() {
                    if n < 0.0 {
                        return Err(
                            "fallback height must be non-negative; write `auto <n>px` or `none`"
                                .into(),
                        );
                    }
                    exact_kernel::style::link_segments();
                    let mut probe = StyleProps::default();
                    if probe
                        .set_dynamic(
                            StyleId::ContainIntrinsicHeight,
                            &StyleValue::Text(lower.as_str().into()),
                        )
                        .is_ok()
                    {
                        return Ok(lower);
                    }
                }
            }
        }
    }
    Err("fallback height takes pixels only; write `auto <n>px` (for example `\"auto 36px\"`) or `none`".into())
}

fn is_other_length(text: &str) -> bool {
    exact_kernel::style::link_segments();
    let mut probe = StyleProps::default();
    probe
        .set_dynamic(StyleId::ColumnWidth, &StyleValue::Text(text.into()))
        .is_ok()
}
