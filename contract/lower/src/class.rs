//! `class=` (LLP 1017 P6): a node names a `style`, or chooses between two
//! with `class=(cond ? A : B)`. Either way its rows come in ahead of the
//! node's own attributes, which win for the same name.

use crate::tags::{self, AttrTarget};
use crate::{err, LowerError, Lowerer};
use contract_syntax::state::state_of;
use contract_syntax::{Attr, Expr, Node, Span};
use exact_kernel_style::StyleId;

pub(super) fn omitted_style_rows(
    attr: &Attr,
) -> impl Iterator<Item = (StyleId, Span, String)> + '_ {
    let Expr::Str(name, _) = &attr.value else {
        unreachable!("an omitted style reads a literal token name")
    };
    tags::rows(attr)
        .into_iter()
        .map(move |row| (row, attr.span, name.clone()))
}

impl Lowerer<'_> {
    /// Validate and index every non-parameterized `style` declaration in `file`.
    pub(crate) fn declare_styles(&mut self, file: &contract_syntax::File) {
        for s in &file.styles {
            if !s.params.is_empty() {
                continue;
            }
            for a in &s.attrs {
                // A state part's row is checked as the row it is; `:active`
                // targets resolve directly, and which rows a state takes is the
                // fold's (`states`, LLP 1121 D8).
                let target = if a.name == crate::states::PRESS_OPACITY_TO {
                    None
                } else {
                    tags::attr_valued(&a.name, &a.value).or_else(|| {
                        state_of(&a.name)
                            .filter(|(_, row)| *row != crate::states::PRESS_OPACITY_TO)
                            .and_then(|(_, row)| tags::attr_valued(row, &a.value))
                    })
                };
                let hidden_press_opacity = state_of(&a.name)
                    .map_or(a.name.as_str(), |(_, row)| row)
                    == crate::states::PRESS_OPACITY_TO;
                match target {
                    Some(
                        tags::AttrTarget::Styles(_)
                        | tags::AttrTarget::Flex
                        | tags::AttrTarget::Shorthand,
                    ) => {}
                    Some(tags::AttrTarget::Prop(p)) if p.styleable() => {} // LLP 1069.011 D12, 1081 Q3
                    // A list's projection, chosen when the view compiles from its class's rows
                    // with its own; `grouped::style` keeps it to a `list` after the expansion.
                    Some(tags::AttrTarget::Prop(exact_kernel_style::PropId::ListStyle)) => {}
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
                            .or_else(|| crate::fields::placeholder_hint(&a.name))
                            .or_else(|| crate::lint::css_hint(&a.name))
                            .or_else(|| {
                                tags::renamed(&a.name).map(|n| {
                                    if n.starts_with(":active ") {
                                        crate::lint::active_migration_hint(&a.name, n)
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
                            message: format!("`style {}` has no attribute `{}`{hint}", s.name, a.name),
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
            if self.styles.insert(s.name.clone(), kept).is_some() {
                self.errors.push(LowerError {
                    id: "lower-style-duplicate",
                    message: format!("`style {}` is declared twice", s.name),
                    span: s.span,
                });
            }
        }
    }

    /// A node's class rows as attributes ([`rows`]), from this file's
    /// styles, as a node that takes no row unwritten has them.
    pub(crate) fn class_rows(
        &self,
        attrs: &[Attr],
    ) -> Result<Option<(String, Vec<Attr>)>, LowerError> {
        if !attrs.iter().any(|a| a.name == "class") {
            return Ok(None);
        }
        let omitted = self.without_inherited(attrs);
        let attrs = omitted.as_deref().unwrap_or(attrs);
        rows(attrs, &|name| self.styles.get(name).map(Vec::as_slice), &[])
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
    rows_mapped(attrs, style, unwritten, None, None)
}

// An explicit overflow policy can make a scroll view a horizontal strip.
// Leave its cross axis to the author, including when a class chooses it.
fn default_axes(attrs: &[Attr]) -> bool {
    !attrs
        .iter()
        .flat_map(tags::rows)
        .any(|row| matches!(row, StyleId::OverflowX | StyleId::OverflowY))
}

pub(crate) fn scroll_sheet(attrs: &[Attr], class: &[Attr], span: Span) -> Vec<Attr> {
    if !default_axes(attrs) || !default_axes(class) {
        return Vec::new();
    }
    crate::grouped::split(&crate::grouped::side_rows(attrs, class, span)).0
}

pub(crate) fn rows_mapped<'s>(
    attrs: &[Attr],
    style: &dyn Fn(&str) -> Option<&'s [Attr]>,
    unwritten: &[(StyleId, Expr)],
    covering: Option<(&Lowerer<'_>, &str)>,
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
            // Resolve the side defaults on each arm before pairing shorthand
            // and longhand rows. An omitted side then takes its local inset.
            let sides = match covering {
                Some((cx, tag)) if match tag {
                    "scroll" => default_axes(attrs) && default_axes(sa) && default_axes(sb),
                    "list" => crate::grouped::grouped_choice(attrs, sa, sb)?,
                    _ => false,
                } => Some((
                    cx.class_with_sides(attrs, sa, c.span)?,
                    cx.class_with_sides(attrs, sb, c.span)?,
                )),
                _ => None,
            };
            let grouped = sides.is_some();
            let (sa, sb) = sides.as_ref().map_or((sa, sb), |(a,b)| (a.as_slice(), b.as_slice()));
            let both: Vec<&Attr> = sa.iter().chain(sb).collect();
            let (sa, sb) = (by_row(sa, &both, unwritten), by_row(sb, &both, unwritten));
            let mut rows: Vec<Attr> = Vec::new();
            for s in sa.iter().chain(&sb) {
                if own(&s.name) || rows.iter().any(|r| r.name == s.name) {
                    continue;
                }
                // Attribute the choice to the written side even when the
                // first class takes its value from the list sheet.
                let s = if grouped && !s.written {
                    sb.iter().find(|r| r.written && r.name == s.name).unwrap_or(s)
                } else {
                    s
                };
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
                        match side.iter().rfind(|r|r.name==s.name && (!grouped || r.written)) {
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
            Node::Use { name, children, .. } => {
                // If this use targets a compiled def, inspect its actual lowered body + slot fill
                // instead of conservatively assuming it contains an absolutely positioned element;
                // matches inline expansion on clipping parents (`LLP 1074` T1).
                let def_holds = self
                    .components
                    .defs
                    .iter()
                    .find(|((n, _), _)| n == name)
                    .is_none_or(|(_, def)| self.may_hold_absolute(&def.component.view));
                def_holds || self.may_hold_absolute(children)
            }
            Node::Children { .. } => true,
            node => node
                .child_lists()
                .into_iter()
                .any(|list| self.may_hold_absolute(list)),
        })
    }
}
