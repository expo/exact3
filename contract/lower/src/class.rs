//! `class=` (LLP 1017 P6): a node names a `style`, or chooses between two
//! with `class=(cond ? A : B)`. Either way its rows come in ahead of the
//! node's own attributes, which win for the same name.

use crate::tags::{self, AttrTarget};
use crate::{err, fields, lint, states, LowerError, Lowerer};
use contract_syntax::state::state_of;
use contract_syntax::{Attr, Expr, File, Node, Span, TemplatePart};
use exact_kernel::StyleId;
use std::collections::BTreeMap;

/// Whether `a` is a composable Contract `style=` reference (`style=Name`, `style=Name(args)`,
/// `style=[base, cond ? on : none]`) rather than HTML inline CSS `style="..."`.
pub(crate) fn is_style_ref_attr(a: &Attr) -> bool {
    a.name == "style" && !matches!(a.value, Expr::Str(..))
}

/// Whether `a` is either legacy `class=` or composable `style=`.
pub(crate) fn is_style_or_class_attr(a: &Attr) -> bool {
    a.name == "class" || is_style_ref_attr(a)
}

/// Collect every style declaration name referenced anywhere inside a `class=` or `style=` expression.
pub(crate) fn style_ref_names<'a>(expr: &'a Expr, out: &mut Vec<&'a str>) {
    match expr {
        Expr::Ident(name, _) | Expr::Call(name, _, _) => {
            if !out.contains(&name.as_str()) {
                out.push(name.as_str());
            }
        }
        Expr::List(items, _) => {
            for item in items {
                style_ref_names(item, out);
            }
        }
        Expr::Ternary(_, yes, no, _) => {
            style_ref_names(yes, out);
            style_ref_names(no, out);
        }
        Expr::Match { some, none, .. } => {
            style_ref_names(some, out);
            style_ref_names(none, out);
        }
        Expr::EnumMatch { arms, .. } => {
            for arm in arms {
                style_ref_names(&arm.body, out);
            }
        }
        _ => {}
    }
}

impl Lowerer<'_> {
    /// Register every `style` declaration (including parameterized `style Name(params)`).
    pub(crate) fn declare_styles(&mut self, file: &File) {
        for s in &file.styles {
            for a in &s.attrs {
                if is_style_ref_attr(a) {
                    continue;
                }
                let target = if a.name == states::PRESS_OPACITY_TO {
                    None
                } else {
                    tags::attr_valued(&a.name, &a.value).or_else(|| {
                        contract_syntax::state::state_of(&a.name)
                            .filter(|(_, row)| *row != states::PRESS_OPACITY_TO)
                            .and_then(|(_, row)| tags::attr_valued(row, &a.value))
                    })
                };
                let hidden_press_opacity = contract_syntax::state::state_of(&a.name)
                    .map_or(a.name.as_str(), |(_, row)| row)
                    == states::PRESS_OPACITY_TO;
                match target {
                    Some(
                        tags::AttrTarget::Styles(_)
                        | tags::AttrTarget::Flex
                        | tags::AttrTarget::Shorthand,
                    ) => {}
                    Some(tags::AttrTarget::Prop(p)) if p.styleable() => {}
                    Some(tags::AttrTarget::Prop(exact_kernel::PropId::ListStyle)) => {}
                    Some(_) => self.errors.push(LowerError {
                        id: "lower-style-attr",
                        message: format!(
                            "`{}` cannot be in `style {}`: a style holds style rows and styleable props (`backgroundMaterial`, `glassGroup`, `buttonStyle`, a list's `listStyle`) only — no `testId`, no handlers, no other props",
                            a.name, s.name
                        ),
                        span: a.span,
                    }),
                    None => {
                        let hint = hidden_press_opacity
                            .then(|| {
                                "; the press's opacity is `opacity` in an `:active` part (LLP 1121 D8)"
                                    .to_string()
                            })
                            .or_else(|| fields::placeholder_hint(&a.name))
                            .or_else(|| lint::css_hint(&a.name))
                            .or_else(|| {
                                tags::renamed(&a.name).map(|n| {
                                    if n.starts_with(":active ") {
                                        lint::active_migration_hint(&a.name, n)
                                    } else {
                                        format!("; `{}` is spelled `{n}` here", a.name)
                                    }
                                })
                            })
                            .or_else(|| {
                                tags::similar_attr(&a.name, true)
                                    .map(|n| format!("; did you mean `{n}`?"))
                            })
                            .unwrap_or_default();
                        self.errors.push(LowerError {
                            id: "lower-unknown-attr",
                            message: format!(
                                "`style {}` has no attribute `{}`{hint}",
                                s.name, a.name
                            ),
                            span: a.span,
                        });
                    }
                }
            }
            let capture = self
                .sites
                .as_ref()
                .is_some_and(|sites| sites.capture_omissions);
            let (kept, omitted) = self.partition_inherited(&s.attrs, capture);
            if omitted.is_empty() {
                self.omitted_styles.remove(&s.name);
            } else {
                self.omitted_styles.insert(s.name.clone(), omitted);
            }
            if !s.params.is_empty() {
                self.style_params.insert(s.name.clone(), s.params.clone());
            }
            if self.styles.insert(s.name.clone(), kept).is_some() {
                self.errors.push(LowerError {
                    id: "lower-style-duplicate",
                    message: format!("`style {}` is declared twice", s.name),
                    span: s.span,
                });
            }
        }
    }

    /// A node's class and composable `style=` rows as attributes, from this file's
    /// styles, as a node that takes no row unwritten has them.
    pub(crate) fn class_rows(
        &self,
        attrs: &[Attr],
    ) -> Result<Option<(String, Vec<Attr>)>, LowerError> {
        if !attrs
            .iter()
            .any(|a| a.name == "class" || is_style_ref_attr(a))
        {
            return Ok(None);
        }
        let omitted = self.without_inherited(attrs);
        let attrs = omitted.as_deref().unwrap_or(attrs);
        self.expand_style_rows(attrs, &[], None)
    }

    /// Expand `class=` and/or composable `style=` attributes into style rows.
    pub(crate) fn expand_style_rows(
        &self,
        attrs: &[Attr],
        unwritten: &[(StyleId, Expr)],
        mut choices: Option<&mut BTreeMap<String, crate::selection::Choice>>,
    ) -> Result<Option<(String, Vec<Attr>)>, LowerError> {
        let style_ref = attrs.iter().find(|a| is_style_ref_attr(a));
        let class_res = rows_mapped(
            attrs,
            &|name| self.styles.get(name).map(Vec::as_slice),
            unwritten,
            choices.as_deref_mut(),
        )?;
        let Some(style_attr) = style_ref else {
            return Ok(class_res);
        };
        let (mut label, base) = class_res.unwrap_or_else(|| (String::new(), Vec::new()));
        let own_attrs: Vec<&Attr> = attrs
            .iter()
            .filter(|a| !is_style_or_class_attr(a))
            .collect();
        let mut names = Vec::new();
        let mut stack = Vec::new();
        let composed = self.apply_style_expr(
            base,
            &style_attr.value,
            unwritten,
            &mut names,
            &mut stack,
            choices.as_deref_mut(),
        )?;
        // Pair shorthands/longhands row-by-row against element own attrs (`LLP 1217.003` S2)
        // so e.g. `style=[base]` (`padding-inline=16`) + `padding-inline-start=24` splits
        // `padding-inline` into start/end and keeps `padding-inline-end=16`.
        let both: Vec<&Attr> = composed.iter().chain(own_attrs.iter().copied()).collect();
        let expanded_composed = by_row(&composed, &both, unwritten);
        let expanded_own = by_row(
            &own_attrs.iter().map(|a| (*a).clone()).collect::<Vec<_>>(),
            &both,
            unwritten,
        );
        let filtered: Vec<Attr> = expanded_composed
            .into_iter()
            .filter(|a| !expanded_own.iter().any(|o| o.name == a.name))
            .collect();
        if !names.is_empty() {
            if !label.is_empty() {
                label.push('+');
            }
            label.push_str(&names.join("+"));
        }
        Ok(Some((label, filtered)))
    }

    fn apply_style_expr(
        &self,
        base: Vec<Attr>,
        expr: &Expr,
        unwritten: &[(StyleId, Expr)],
        names: &mut Vec<String>,
        stack: &mut Vec<String>,
        mut choices: Option<&mut BTreeMap<String, crate::selection::Choice>>,
    ) -> Result<Vec<Attr>, LowerError> {
        match expr {
            Expr::None(_) => Ok(base),
            Expr::Ident(name, span) => {
                names.push(name.clone());
                let top = self.instantiate_style(name, &[], *span, unwritten, stack)?;
                Ok(overlay_rows(base, top, unwritten))
            }
            Expr::Call(name, args, span) => {
                names.push(name.clone());
                let top = self.instantiate_style(name, args, *span, unwritten, stack)?;
                Ok(overlay_rows(base, top, unwritten))
            }
            Expr::List(items, _) => {
                let mut acc = base;
                for item in items {
                    acc = self.apply_style_expr(
                        acc,
                        item,
                        unwritten,
                        names,
                        stack,
                        choices.as_deref_mut(),
                    )?;
                }
                Ok(acc)
            }
            Expr::Ternary(cond, yes, no, span) => {
                let left = self.apply_style_expr(
                    base.clone(),
                    yes,
                    unwritten,
                    names,
                    stack,
                    choices.as_deref_mut(),
                )?;
                let right = self.apply_style_expr(
                    base,
                    no,
                    unwritten,
                    names,
                    stack,
                    choices.as_deref_mut(),
                )?;
                merge_branch_rows(cond, &left, &right, unwritten, *span, choices)
            }
            Expr::EnumMatch {
                subject,
                arms,
                span,
            } => {
                let mut arm_rows: Vec<Vec<Attr>> = Vec::with_capacity(arms.len());
                for arm in arms {
                    arm_rows.push(self.apply_style_expr(
                        base.clone(),
                        &arm.body,
                        unwritten,
                        names,
                        stack,
                        None,
                    )?);
                }
                merge_enum_match_rows(subject, arms, &arm_rows, unwritten, *span)
            }
            _ => err(
                "lower-style-ref",
                "`style=` composes declared styles: `style=Name`, `style=Name(args)`, `style=[base, cond ? on : none]`",
                expr.span(),
            ),
        }
    }

    fn instantiate_style(
        &self,
        name: &str,
        args: &[Expr],
        span: Span,
        unwritten: &[(StyleId, Expr)],
        stack: &mut Vec<String>,
    ) -> Result<Vec<Attr>, LowerError> {
        if stack.iter().any(|s| s == name) || stack.len() >= 8 {
            let chain = if stack.iter().any(|s| s == name) {
                format!("{} -> {name}", stack.join(" -> "))
            } else {
                format!("depth > 8 ({} -> {name})", stack.join(" -> "))
            };
            return err(
                "lower-style-cycle",
                format!("`style {name}` composes itself cyclically or exceeds depth 8 ({chain})"),
                span,
            );
        }
        let Some(rows) = self.styles.get(name) else {
            return err(
                "lower-unknown-class",
                format!("`style={name}`: no `style {name}` in this file"),
                span,
            );
        };
        let mut map: BTreeMap<&str, Expr> = BTreeMap::new();
        if let Some(params) = self.style_params.get(name) {
            for (i, p) in params.iter().enumerate() {
                let val = if let Some(arg) = args.get(i) {
                    arg.clone()
                } else if let Some(def) = &p.default {
                    def.clone()
                } else {
                    return err(
                        "lower-style-arity",
                        format!("`style {name}` requires argument `{}`", p.name),
                        span,
                    );
                };
                map.insert(p.name.as_str(), val);
            }
        }
        stack.push(name.to_owned());
        let res = (|| -> Result<Vec<Attr>, LowerError> {
            let mut base_rows = Vec::new();
            let mut own_rows = Vec::with_capacity(rows.len());
            for a in rows {
                if is_style_ref_attr(a) {
                    let base_expr = if map.is_empty() {
                        a.value.clone()
                    } else {
                        subst_style_ref_expr(&a.value, &map)
                    };
                    let mut nested_names = Vec::new();
                    base_rows = self.apply_style_expr(
                        base_rows,
                        &base_expr,
                        unwritten,
                        &mut nested_names,
                        stack,
                        None,
                    )?;
                } else if map.is_empty() {
                    own_rows.push(a.clone());
                } else {
                    own_rows.push(Attr {
                        value: subst_style_expr(&a.value, &map),
                        ..a.clone()
                    });
                }
            }
            Ok(overlay_rows(base_rows, own_rows, unwritten))
        })();
        stack.pop();
        res
    }
}

/// Overlay `top` style rows onto `base` left-to-right, pairing shorthands row-by-row when they overlap.
fn overlay_rows(base: Vec<Attr>, top: Vec<Attr>, unwritten: &[(StyleId, Expr)]) -> Vec<Attr> {
    if base.is_empty() {
        return top;
    }
    if top.is_empty() {
        return base;
    }
    let both: Vec<&Attr> = base.iter().chain(&top).collect();
    let base = by_row(&base, &both, unwritten);
    let top = by_row(&top, &both, unwritten);
    let mut out = base;
    for row in top {
        if let Some(pos) = out.iter().position(|r| r.name == row.name) {
            out[pos] = row;
        } else {
            out.push(row);
        }
    }
    out
}

/// Merge two conditional style branches (`cond ? left : right`) preserving identical literals.
fn merge_branch_rows(
    cond: &Expr,
    left: &[Attr],
    right: &[Attr],
    unwritten: &[(StyleId, Expr)],
    span: Span,
    mut choices: Option<&mut BTreeMap<String, crate::selection::Choice>>,
) -> Result<Vec<Attr>, LowerError> {
    let both: Vec<&Attr> = left.iter().chain(right).collect();
    let sa = by_row(left, &both, unwritten);
    let sb = by_row(right, &both, unwritten);
    let mut rows: Vec<Attr> = Vec::new();
    for s in sa.iter().chain(&sb) {
        if rows.iter().any(|r| r.name == s.name) {
            continue;
        }
        let side = |style: &[Attr]| {
            style.iter().rfind(|r| r.name == s.name).map_or_else(
                || absent(s, unwritten, span).unwrap_or(Expr::None(span)),
                |r| r.value.clone(),
            )
        };
        let (va, vb) = (side(&sa), side(&sb));
        let styleable = matches!(crate::tags::attr(&s.name), Some(crate::tags::AttrTarget::Prop(p)) if p.styleable());
        if styleable && (matches!(va, Expr::None(_)) || matches!(vb, Expr::None(_))) {
            return err(
                "lower-style-prop",
                format!(
                    "conditional `style`: `{}` is set on one side and not the other; set it on both or neither",
                    s.name
                ),
                s.span,
            );
        }
        if let Some(choices) = &mut choices {
            let choice = |side: &[Attr], value: &Expr| match side.iter().rfind(|r| r.name == s.name)
            {
                Some(row) => crate::selection::Choice::row(value, row.span),
                None => crate::selection::Choice::unwritten(s.span),
            };
            choices.insert(
                s.name.clone(),
                crate::selection::Choice::choose(
                    cond.clone(),
                    choice(&sa, &va),
                    choice(&sb, &vb),
                    None,
                    Some(span),
                )?,
            );
        }
        let value = if expr_same_literal(&va, &vb) {
            va
        } else {
            Expr::Ternary(Box::new(cond.clone()), Box::new(va), Box::new(vb), span)
        };
        let written = s.written && !crate::states::metric_in(&value);
        rows.push(Attr {
            value,
            written,
            ..s.clone()
        });
    }
    Ok(rows)
}

fn expr_same_literal(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Str(x, _), Expr::Str(y, _)) => x == y,
        (Expr::Number(x, _), Expr::Number(y, _)) => x == y,
        (Expr::Bool(x, _), Expr::Bool(y, _)) => x == y,
        (Expr::None(_), Expr::None(_)) => true,
        _ => false,
    }
}

fn merge_enum_match_rows(
    subject: &Expr,
    arms: &[contract_syntax::EnumMatchArm],
    arm_rows: &[Vec<Attr>],
    unwritten: &[(StyleId, Expr)],
    span: Span,
) -> Result<Vec<Attr>, LowerError> {
    let all: Vec<&Attr> = arm_rows.iter().flat_map(|r| r.iter()).collect();
    let normalized: Vec<Vec<Attr>> = arm_rows
        .iter()
        .map(|r| by_row(r, &all, unwritten))
        .collect();
    let mut rows: Vec<Attr> = Vec::new();
    for s in normalized.iter().flat_map(|r| r.iter()) {
        if rows.iter().any(|r| r.name == s.name) {
            continue;
        }
        let values: Vec<Expr> = normalized
            .iter()
            .map(|arm_set| {
                arm_set.iter().rfind(|r| r.name == s.name).map_or_else(
                    || absent(s, unwritten, span).unwrap_or(Expr::None(span)),
                    |r| r.value.clone(),
                )
            })
            .collect();
        let styleable = matches!(
            crate::tags::attr(&s.name),
            Some(crate::tags::AttrTarget::Prop(p)) if p.styleable()
        );
        if styleable && values.iter().any(|v| matches!(v, Expr::None(_))) {
            return err(
                "lower-style-prop",
                format!(
                    "conditional `style`: `{}` is set on one match arm and not another; set it on all arms or none",
                    s.name
                ),
                s.span,
            );
        }
        let value = if values.windows(2).all(|w| expr_same_literal(&w[0], &w[1])) {
            values.into_iter().next().unwrap_or(Expr::None(span))
        } else {
            Expr::EnumMatch {
                subject: Box::new(subject.clone()),
                arms: arms
                    .iter()
                    .zip(values)
                    .map(|(arm, body)| contract_syntax::EnumMatchArm {
                        body,
                        ..arm.clone()
                    })
                    .collect(),
                span,
            }
        };
        let written = s.written && !crate::states::metric_in(&value);
        rows.push(Attr {
            value,
            written,
            ..s.clone()
        });
    }
    Ok(rows)
}

/// Style-ref-aware parameter substitution for a leading `style=...` line inside a parameterized
/// `style` declaration: never substitutes parameter values over style declaration names.
fn subst_style_ref_expr(e: &Expr, map: &BTreeMap<&str, Expr>) -> Expr {
    match e {
        Expr::None(_) | Expr::Ident(..) | Expr::Member(..) => e.clone(),
        Expr::Call(name, args, sp) => Expr::Call(
            name.clone(),
            args.iter().map(|a| subst_style_expr(a, map)).collect(),
            *sp,
        ),
        Expr::List(items, sp) => Expr::List(
            items.iter().map(|x| subst_style_ref_expr(x, map)).collect(),
            *sp,
        ),
        Expr::Ternary(c, y, n, sp) => Expr::Ternary(
            Box::new(subst_style_expr(c, map)),
            Box::new(subst_style_ref_expr(y, map)),
            Box::new(subst_style_ref_expr(n, map)),
            *sp,
        ),
        Expr::EnumMatch {
            subject,
            arms,
            span,
        } => Expr::EnumMatch {
            subject: Box::new(subst_style_expr(subject, map)),
            arms: arms
                .iter()
                .map(|arm| {
                    let mut inner = map.clone();
                    for b in &arm.bindings {
                        inner.remove(b.as_str());
                    }
                    contract_syntax::EnumMatchArm {
                        guard: arm.guard.as_ref().map(|g| subst_style_expr(g, &inner)),
                        body: subst_style_ref_expr(&arm.body, &inner),
                        ..arm.clone()
                    }
                })
                .collect(),
            span: *span,
        },
        other => subst_style_expr(other, map),
    }
}

fn subst_style_expr(e: &Expr, map: &BTreeMap<&str, Expr>) -> Expr {
    match e {
        Expr::Ident(n, _) => map.get(n.as_str()).cloned().unwrap_or_else(|| e.clone()),
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) => e.clone(),
        Expr::Some(inner, sp) => Expr::Some(Box::new(subst_style_expr(inner, map)), *sp),
        Expr::Unary(op, inner, sp) => Expr::Unary(*op, Box::new(subst_style_expr(inner, map)), *sp),
        Expr::Binary(op, l, r, sp) => Expr::Binary(
            *op,
            Box::new(subst_style_expr(l, map)),
            Box::new(subst_style_expr(r, map)),
            *sp,
        ),
        Expr::Ternary(c, y, n, sp) => Expr::Ternary(
            Box::new(subst_style_expr(c, map)),
            Box::new(subst_style_expr(y, map)),
            Box::new(subst_style_expr(n, map)),
            *sp,
        ),
        Expr::Member(obj, f, sp) => {
            Expr::Member(Box::new(subst_style_expr(obj, map)), f.clone(), *sp)
        }
        Expr::Call(n, args, sp) => Expr::Call(
            n.clone(),
            args.iter().map(|a| subst_style_expr(a, map)).collect(),
            *sp,
        ),
        Expr::NamedArg(n, v, sp) => {
            Expr::NamedArg(n.clone(), Box::new(subst_style_expr(v, map)), *sp)
        }
        Expr::List(items, sp) => Expr::List(
            items.iter().map(|x| subst_style_expr(x, map)).collect(),
            *sp,
        ),
        Expr::Template(parts, sp) => Expr::Template(
            parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(t) => TemplatePart::Text(t.clone()),
                    TemplatePart::Expr(x) => TemplatePart::Expr(subst_style_expr(x, map)),
                })
                .collect(),
            *sp,
        ),
        Expr::Let {
            name,
            value,
            body,
            authored,
            pat,
            span,
        } => {
            let value = Box::new(subst_style_expr(value, map));
            let mut inner = map.clone();
            inner.remove(name.as_str());
            Expr::Let {
                name: name.clone(),
                value,
                body: Box::new(subst_style_expr(body, &inner)),
                authored: *authored,
                pat: pat.clone(),
                span: *span,
            }
        }
        Expr::Match {
            subject,
            var,
            some,
            none,
            span,
        } => {
            let subject = Box::new(subst_style_expr(subject, map));
            let mut inner = map.clone();
            inner.remove(var.as_str());
            Expr::Match {
                subject,
                var: var.clone(),
                some: Box::new(subst_style_expr(some, &inner)),
                none: Box::new(subst_style_expr(none, map)),
                span: *span,
            }
        }
        Expr::EnumMatch {
            subject,
            arms,
            span,
        } => Expr::EnumMatch {
            subject: Box::new(subst_style_expr(subject, map)),
            arms: arms
                .iter()
                .map(|arm| {
                    let mut inner = map.clone();
                    for b in &arm.bindings {
                        inner.remove(b.as_str());
                    }
                    contract_syntax::EnumMatchArm {
                        guard: arm.guard.as_ref().map(|g| subst_style_expr(g, &inner)),
                        body: subst_style_expr(&arm.body, &inner),
                        ..arm.clone()
                    }
                })
                .collect(),
            span: *span,
        },
        Expr::Arrow {
            params,
            param_pats,
            body,
            span,
        } => {
            let mut inner = map.clone();
            for p in params {
                inner.remove(p.as_str());
            }
            Expr::Arrow {
                params: params.clone(),
                param_pats: param_pats.clone(),
                body: Box::new(subst_style_expr(body, &inner)),
                span: *span,
            }
        }
        Expr::Typed(inner, ty, sp) => {
            Expr::Typed(Box::new(subst_style_expr(inner, map)), ty.clone(), *sp)
        }
        _ => e.clone(),
    }
}

/// A node's class rows as attributes, with a label for the source map: a
/// named style's rows as declared; a choice's as one `cond ? A's : B's` per
/// attribute either style sets. A side that does not set a row is what the
/// node takes unwritten (`unwritten`: its tag's fixed rows, a link's
/// colour), else `none`, an explicit unset the runner clears to the
/// kernel's default. Attributes that write one row under different names (a
/// shorthand and its longhand) are paired row by row, so neither side's
/// unset clears what it set under the other name. Rows the node itself sets
/// are left out. `style` finds a style's rows by name.
pub(crate) fn rows<'s>(
    attrs: &[Attr],
    style: &dyn Fn(&str) -> Option<&'s [Attr]>,
    unwritten: &[(StyleId, Expr)],
) -> Result<Option<(String, Vec<Attr>)>, LowerError> {
    rows_mapped(attrs, style, unwritten, None)
}
pub(crate) fn rows_mapped<'s>(
    attrs: &[Attr],
    style: &dyn Fn(&str) -> Option<&'s [Attr]>,
    unwritten: &[(StyleId, Expr)],
    mut choices: Option<&mut std::collections::BTreeMap<String, crate::selection::Choice>>,
) -> Result<Option<(String, Vec<Attr>)>, LowerError> {
    let Some(c) = attrs.iter().find(|a| a.name == "class") else {
        return Ok(None);
    };
    let own = |name: &str| attrs.iter().any(|a| a.name == name);
    let style = |name: &str, span| -> Result<&'s [Attr], LowerError> {
        style(name).ok_or_else(|| LowerError {
            id: "lower-unknown-class",
            message: format!("`class={name}`: no `style {name}` in this file"),
            span,
        })
    };
    match &c.value {
        Expr::Ident(name, _) => {
            let rows = style(name, c.span)?
                .iter()
                .filter(|s| !own(&s.name))
                .cloned()
                .collect();
            Ok(Some((name.clone(), rows)))
        }
        Expr::Ternary(cond, yes, no, span) => {
            let (Expr::Ident(a, _), Expr::Ident(b, _)) = (&**yes, &**no) else {
                return err(
                    "lower-class-name",
                    "`class=(cond ? A : B)` chooses between two styles by name",
                    c.span,
                );
            };
            let (sa, sb) = (style(a, yes.span())?, style(b, no.span())?);
            let both: Vec<&Attr> = sa.iter().chain(sb).collect();
            let (sa, sb) = (by_row(sa, &both, unwritten), by_row(sb, &both, unwritten));
            let mut rows: Vec<Attr> = Vec::new();
            for s in sa.iter().chain(&sb) {
                if own(&s.name) || rows.iter().any(|r| r.name == s.name) {
                    continue;
                }
                let side = |style: &[Attr]| {
                    style.iter().rfind(|r| r.name == s.name).map_or_else(
                        || absent(s, unwritten, *span).unwrap_or(Expr::None(*span)),
                        |r| r.value.clone(),
                    )
                };
                let (va, vb) = (side(&sa), side(&sb));
                // @ref LLP 1069.011 D12 — a prop has no `none` to fall to.
                let styleable = matches!(crate::tags::attr(&s.name), Some(crate::tags::AttrTarget::Prop(p)) if p.styleable());
                if styleable && (matches!(va, Expr::None(_)) || matches!(vb, Expr::None(_))) {
                    return err(
                        "lower-style-prop",
                        format!("`class=(cond ? {a} : {b})`: `{}` is set by one style and not the other; set it in both or neither", s.name),
                        s.span,
                    );
                }
                if let Some(choices) = &mut choices {
                    let choice = |side: &[Attr], value: &Expr| {
                        match side.iter().rfind(|r|r.name==s.name) {
                            Some(row)=>crate::selection::Choice::row(value,row.span),
                            None=>crate::selection::Choice::unwritten(s.span),
                        }
                    };
                    choices.insert(
                        s.name.clone(),
                        crate::selection::Choice::choose(
                            (**cond).clone(),
                            choice(&sa, &va),
                            choice(&sb, &vb),
                            None,
                            Some(c.span),
                        )?,
                    );
                }
                // The same literal on both sides is that literal: what lets
                // a shared `font-family` be chosen.
                let value = match (&va, &vb) {
                    (Expr::Str(x, _), Expr::Str(y, _)) if x == y => va.clone(),
                    (Expr::Number(x, _), Expr::Number(y, _)) if x == y => va.clone(),
                    _ => Expr::Ternary(cond.clone(), Box::new(va), Box::new(vb), *span),
                };
                // No author's row may hold a metric the compiler writes (an
                // `hr`'s hairline): a choice with a side that takes one
                // unwritten is unwritten, as a state's fold over one is.
                let written = s.written && !crate::states::metric_in(&value);
                rows.push(Attr {
                    value,
                    written,
                    ..s.clone()
                });
            }
            Ok(Some((format!("{a}/{b}"), rows)))
        }
        _ => err(
            "lower-class-name",
            "`class=` names a style declared with `style Name`, or chooses between two: `class=(cond ? A : B)`",
            c.span,
        ),
    }
}

/// What `a`'s rows are on a node whose class choice leaves them unset: the
/// value they take unwritten when each takes the same one, `none` when none
/// takes one, and `None` when they differ, so that `a` is paired row by row
/// ([`by_row`]). A state part's row takes none here: its base is the fold's
/// (`Lowerer::fold_states`).
fn absent(a: &Attr, unwritten: &[(StyleId, Expr)], span: Span) -> Option<Expr> {
    if state_of(&a.name).is_some() {
        return Some(Expr::None(span));
    }
    let mut values = crate::anatomy::rows_of(a)
        .into_iter()
        .map(|row| unwritten.iter().rfind(|(id, _)| *id == row).map(|(_, e)| e));
    let first = values.next().flatten();
    values
        .all(|v| v == first)
        .then(|| first.cloned().unwrap_or(Expr::None(span)))
}

/// `style`'s attributes in a class choice, `both` the two styles'
/// attributes together: each that writes a row another name among `both`
/// writes in the same state layer, or whose rows differ unwritten
/// ([`absent`]), as one attribute a row ([`longhands`]).
fn by_row(style: &[Attr], both: &[&Attr], unwritten: &[(StyleId, Expr)]) -> Vec<Attr> {
    let layer = |a: &Attr| state_of(&a.name).map(|(s, _)| s.to_string());
    style
        .iter()
        .flat_map(|a| {
            let ids = crate::anatomy::rows_of(a);
            let shared = both.iter().any(|o| {
                o.name != a.name
                    && layer(o) == layer(a)
                    && crate::anatomy::rows_of(o).iter().any(|id| ids.contains(id))
            });
            let mixed = absent(a, unwritten, a.span).is_none();
            (shared || mixed)
                .then(|| longhands(a))
                .flatten()
                .unwrap_or_else(|| vec![a.clone()])
        })
        .collect()
}

/// `a` as one attribute per row it writes, each named by the row's own
/// longhand and valued as `a`'s lowering projects it onto that row. `None`
/// where a row has no longhand, for `font` (whose shorthand also marks the
/// node), and for a computed value of a box shorthand, which only its own
/// lowering splits (`shorthands::computed_list`).
fn longhands(a: &Attr) -> Option<Vec<Attr>> {
    fn literal(e: &Expr) -> bool {
        match e {
            Expr::Str(..) | Expr::Number(..) | Expr::None(_) => true,
            Expr::Ternary(_, yes, no, _) => literal(yes) && literal(no),
            _ => false,
        }
    }
    let (state, name) = match state_of(&a.name) {
        Some((s, row)) => (Some(s), row),
        None => (None, a.name.as_str()),
    };
    let ids = crate::anatomy::rows_of(a);
    let values: Vec<Expr> = match tags::attr_valued(name, &a.value)? {
        AttrTarget::Styles([_]) => vec![a.value.clone()],
        AttrTarget::Styles(rows) if crate::values::four_sided(rows) => {
            match crate::shorthands::sides(name, &a.value).ok()? {
                Some(sides) => sides,
                None if literal(&a.value) => vec![a.value.clone(); rows.len()],
                None => return None,
            }
        }
        AttrTarget::Shorthand if name != "font" => (0..ids.len())
            .map(|i| crate::shorthands::component(&a.value, name, i).ok())
            .collect::<Option<_>>()?,
        AttrTarget::Flex => (0..ids.len())
            .map(|i| crate::values::flex_component(&a.value, i).ok())
            .collect::<Option<_>>()?,
        _ => return None,
    };
    ids.iter()
        .zip(values)
        .map(|(id, value)| {
            let longhand = crate::style_names::STYLE_NAMES
                .iter()
                .find(|(_, _, t)| matches!(t, AttrTarget::Styles(rows) if *rows == [*id]))?
                .0;
            let name = match state {
                Some(s) => contract_syntax::state::state_attr(&format!(":{s}"), longhand),
                None => longhand.to_string(),
            };
            Some(Attr {
                name,
                value,
                ..a.clone()
            })
        })
        .collect()
}

impl Lowerer<'_> {
    /// Whether an absolutely positioned box can be among `nodes` or under
    /// them (LLP 1074 T1): a `position` that is not a literal `static` or
    /// `relative`, its own or its class's; a component, a slot or a native
    /// view, whose insides aren't seen here; a canvas; a row that exits or
    /// moves in its layout (the web host takes a leaving row out of flow). A
    /// box that clips or transforms with none of these under it is the
    /// containing block of nothing, so it needs no `position: relative`.
    pub(crate) fn may_hold_absolute(&self, nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                let class = self.class_rows(attrs).ok().flatten().map(|(_, rows)| rows);
                let rows = attrs.iter().chain(class.iter().flatten());
                let positioned = |a: &Attr| {
                    a.name == "position"
                        && !matches!(&a.value, Expr::Str(v, _) if v == "static" || v == "relative" || v == "sticky")
                };
                let moves = |a: &Attr| {
                    matches!(
                        a.name.as_str(),
                        "-exact-exit-animation" | "-exact-layout-transition"
                    )
                };
                rows.clone().any(|a| positioned(a) || moves(a))
                    || crate::tags::tag(tag).is_none()
                    || tag == "canvas"
                    || self.may_hold_absolute(children)
            }
            Node::Use { .. } | Node::Children { .. } => true,
            node => node
                .child_lists()
                .into_iter()
                .any(|list| self.may_hold_absolute(list)),
        })
    }
}
