//! View-tree normalization for Contract vNext (`with style(...)`, `style=[...]`,
//! `@section`/`@grid`/`@sticky`/`@rows`/`@loading`/`@error`/`@empty` on `list`,
//! `a11y-merge=true`, upward `chrome`, `empty` nodes, and view `let` scoping).

use super::merge_attrs;
use crate::ast::vnext::{
    ChromeDecl, VNextSyntax, EMPTY_NODE_TAG, SECTION_TAG_PREFIX, STYLE_LIST_ATTR, WITH_STYLE_TAG,
};
use crate::ast::{Attr, Expr, Node, TemplatePart};
use crate::parser::SyntaxError;
use crate::Span;
use std::collections::{BTreeMap, BTreeSet};

/// Wrap `let name = val` around every expression in `nodes` that references `name`
/// (without capturing shadowed binders inside `for` or `match`).
pub(crate) fn wrap_let_in_nodes(nodes: &mut [Node], name: &str, val: &Expr, span: Span) {
    for n in nodes {
        match n {
            Node::Element {
                positional,
                attrs,
                children,
                ..
            } => {
                for p in positional {
                    wrap_let_in_expr(p, name, val, span);
                }
                for a in attrs {
                    // Event handlers take an action reference, never a `let`-wrapped expr.
                    if !is_handler_attr(&a.name) {
                        wrap_let_in_expr(&mut a.value, name, val, span);
                    }
                }
                wrap_let_in_nodes(children, name, val, span);
            }
            Node::Use { args, children, .. } => {
                for a in args {
                    wrap_let_in_expr(&mut a.value, name, val, span);
                }
                wrap_let_in_nodes(children, name, val, span);
            }
            Node::When {
                cond,
                then,
                otherwise,
                ..
            } => {
                wrap_let_in_expr(cond, name, val, span);
                wrap_let_in_nodes(then, name, val, span);
                wrap_let_in_nodes(otherwise, name, val, span);
            }
            Node::Each {
                var,
                index,
                list,
                key,
                body,
                ..
            } => {
                wrap_let_in_expr(list, name, val, span);
                let shadowed = var == name || index.as_deref() == Some(name);
                if !shadowed {
                    wrap_let_in_expr(key, name, val, span);
                    wrap_let_in_nodes(body, name, val, span);
                }
            }
            Node::Match {
                subject,
                some,
                none,
                ..
            } => {
                wrap_let_in_expr(subject, name, val, span);
                if some.0 != name {
                    wrap_let_in_nodes(&mut some.1, name, val, span);
                }
                wrap_let_in_nodes(none, name, val, span);
            }
            Node::Children { .. } => {}
        }
    }
}

fn is_handler_attr(name: &str) -> bool {
    matches!(
        name,
        "press"
            | "change"
            | "input"
            | "submit"
            | "focus"
            | "blur"
            | "keydown"
            | "keyup"
            | "scroll"
            | "reachend"
            | "navigate"
            | "hover"
            | "load"
            | "error"
            | "doubleclick"
            | "contextmenu"
            | "swiperight"
            | "swipeleft"
    )
}

fn wrap_let_in_expr(expr: &mut Expr, name: &str, val: &Expr, span: Span) {
    if !expr_mentions_free(expr, name) {
        return;
    }
    let body = std::mem::replace(expr, Expr::None(span));
    *expr = Expr::Let {
        name: name.to_string(),
        value: Box::new(val.clone()),
        body: Box::new(body),
        span,
    };
}

fn expr_mentions_free(expr: &Expr, target: &str) -> bool {
    match expr {
        Expr::Ident(n, _) => n == target,
        Expr::Member(obj, _, _) => expr_mentions_free(obj, target),
        Expr::Call(_, args, _) | Expr::List(args, _) | Expr::EnumVariant { args, .. } => {
            args.iter().any(|a| expr_mentions_free(a, target))
        }
        Expr::Template(parts, _) => parts.iter().any(|p| match p {
            TemplatePart::Expr(e) => expr_mentions_free(e, target),
            TemplatePart::Text(_) => false,
        }),
        Expr::Some(inner, _)
        | Expr::Unary(_, inner, _)
        | Expr::NamedArg(_, inner, _)
        | Expr::ParseId { expr: inner, .. }
        | Expr::Typed(inner, _, _) => expr_mentions_free(inner, target),
        Expr::Binary(_, a, b, _) => expr_mentions_free(a, target) || expr_mentions_free(b, target),
        Expr::Ternary(c, a, b, _) => {
            expr_mentions_free(c, target)
                || expr_mentions_free(a, target)
                || expr_mentions_free(b, target)
        }
        Expr::Match {
            subject,
            var,
            some,
            none,
            ..
        } => {
            expr_mentions_free(subject, target)
                || (var != target && expr_mentions_free(some, target))
                || expr_mentions_free(none, target)
        }
        Expr::EnumMatch { subject, arms, .. } => {
            expr_mentions_free(subject, target)
                || arms.iter().any(|arm| {
                    !arm.bindings.iter().any(|b| b == target)
                        && expr_mentions_free(&arm.body, target)
                })
        }
        Expr::Arrow { params, body, .. } => {
            !params.iter().any(|p| p == target) && expr_mentions_free(body, target)
        }
        Expr::Let {
            name, value, body, ..
        } => {
            expr_mentions_free(value, target)
                || (name != target && expr_mentions_free(body, target))
        }
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) => false,
    }
}

/// Normalize view nodes: drop `@empty`, propagate `with style(...)` defaults,
/// expand `style=[...]`, handle `a11y-merge=true`, and lower `@section`s on `list`.
pub(super) fn normalize_view_nodes(
    nodes: &[Node],
    lexical_defaults: &[Attr],
    vnext: &VNextSyntax,
    static_styles: &BTreeMap<String, Vec<Attr>>,
) -> Result<Vec<Node>, SyntaxError> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Element { tag, .. } if tag == EMPTY_NODE_TAG => {}
            Node::Element {
                tag,
                attrs,
                children,
                ..
            } if tag == WITH_STYLE_TAG => {
                let merged = merge_attrs(lexical_defaults, attrs);
                let expanded = normalize_view_nodes(children, &merged, vnext, static_styles)?;
                out.extend(expanded);
            }
            Node::Element {
                tag,
                positional,
                attrs,
                children,
                span,
                instance,
            } => {
                // Lower `@section` children on `list` before normalizing children.
                if tag == "list"
                    && children.iter().any(|ch| {
                        matches!(ch, Node::Element { tag, .. } if tag.starts_with(SECTION_TAG_PREFIX))
                    })
                {
                    let lowered = lower_list_sections(
                        attrs,
                        children,
                        *span,
                        *instance,
                        lexical_defaults,
                        vnext,
                        static_styles,
                    )?;
                    out.extend(lowered);
                    continue;
                }

                let mut final_attrs = expand_style_list_attrs(attrs, vnext, static_styles)?;

                // Apply lexical `with style(...)` defaults to elements that don't override them.
                if !lexical_defaults.is_empty() {
                    for def in lexical_defaults {
                        if applies_lexical_default(tag, &def.name)
                            && !final_attrs.iter().any(|a| a.name == def.name)
                        {
                            final_attrs.push(Attr {
                                written: false,
                                ..def.clone()
                            });
                        }
                    }
                }

                let final_children =
                    normalize_view_nodes(children, lexical_defaults, vnext, static_styles)?;

                // `a11y-merge=true`: derive merged accessible label from child text when
                // `aria-label` is absent, then strip `a11y-merge` before lowering.
                if let Some(pos) = final_attrs.iter().position(|a| a.name == "a11y-merge") {
                    let merge_attr = final_attrs.remove(pos);
                    let enabled = !matches!(merge_attr.value, Expr::Bool(false, _));
                    if enabled && !final_attrs.iter().any(|a| a.name == "aria-label") {
                        if let Some(label) = collect_merged_label(&final_children, merge_attr.span)
                        {
                            final_attrs.push(Attr {
                                name: "aria-label".into(),
                                value: label,
                                span: merge_attr.span,
                                written: true,
                            });
                        }
                    }
                }

                out.push(Node::Element {
                    tag: tag.clone(),
                    positional: positional.clone(),
                    attrs: final_attrs,
                    children: final_children,
                    span: *span,
                    instance: *instance,
                });
            }
            Node::Use {
                name,
                args,
                children,
                span,
            } => {
                out.push(Node::Use {
                    name: name.clone(),
                    args: args.clone(),
                    children: normalize_view_nodes(
                        children,
                        lexical_defaults,
                        vnext,
                        static_styles,
                    )?,
                    span: *span,
                });
            }
            Node::When {
                tag,
                cond,
                then,
                otherwise,
                span,
            } => {
                out.push(Node::When {
                    tag: *tag,
                    cond: cond.clone(),
                    then: normalize_view_nodes(then, lexical_defaults, vnext, static_styles)?,
                    otherwise: normalize_view_nodes(
                        otherwise,
                        lexical_defaults,
                        vnext,
                        static_styles,
                    )?,
                    span: *span,
                });
            }
            Node::Each {
                tag,
                var,
                index,
                list,
                key,
                body,
                span,
            } => {
                out.push(Node::Each {
                    tag: *tag,
                    var: var.clone(),
                    index: index.clone(),
                    list: list.clone(),
                    key: key.clone(),
                    body: normalize_view_nodes(body, lexical_defaults, vnext, static_styles)?,
                    span: *span,
                });
            }
            Node::Match {
                tag,
                subject,
                some,
                none,
                span,
            } => {
                out.push(Node::Match {
                    tag: *tag,
                    subject: subject.clone(),
                    some: (
                        some.0.clone(),
                        normalize_view_nodes(&some.1, lexical_defaults, vnext, static_styles)?,
                    ),
                    none: normalize_view_nodes(none, lexical_defaults, vnext, static_styles)?,
                    span: *span,
                });
            }
            Node::Children { span } => out.push(Node::Children { span: *span }),
        }
    }
    Ok(out)
}

fn applies_lexical_default(tag: &str, attr: &str) -> bool {
    match attr {
        "color" | "font-size" | "font-weight" | "font-family" | "line-height"
        | "letter-spacing" => tag == "text",
        "color-scheme" => matches!(tag, "column" | "row" | "view" | "main" | "scroll"),
        _ => true,
    }
}

/// Expand `style=[base, cond ? active : none, chip(active)]` into merged node attributes.
fn expand_style_list_attrs(
    attrs: &[Attr],
    vnext: &VNextSyntax,
    static_styles: &BTreeMap<String, Vec<Attr>>,
) -> Result<Vec<Attr>, SyntaxError> {
    let Some(pos) = attrs.iter().position(|a| a.name == STYLE_LIST_ATTR) else {
        return Ok(attrs.to_vec());
    };
    let style_attr = &attrs[pos];
    let items: Vec<&Expr> = match &style_attr.value {
        Expr::List(xs, _) => xs.iter().collect(),
        other => vec![other],
    };

    // Fast path: single static `style=[Card]` -> `class=Card` (preserves 0 B static CSS!).
    if items.len() == 1 {
        if let Expr::Ident(name, sp) = items[0] {
            if static_styles.contains_key(name.as_str())
                && !vnext
                    .param_styles
                    .get(name.as_str())
                    .is_some_and(|d| !d.params.is_empty())
            {
                let mut out: Vec<Attr> = attrs
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != pos)
                    .map(|(_, a)| a.clone())
                    .collect();
                if !out.iter().any(|a| a.name == "class") {
                    out.push(Attr {
                        name: "class".into(),
                        value: Expr::Ident(name.clone(), *sp),
                        span: style_attr.span,
                        written: true,
                    });
                }
                return Ok(out);
            }
        }
    }

    let mut composed: Vec<Attr> = Vec::new();
    for item in items {
        let rows = resolve_style_item(item, &composed, vnext, static_styles)?;
        composed = merge_attrs(&composed, &rows);
    }

    let explicit: Vec<Attr> = attrs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != pos)
        .map(|(_, a)| a.clone())
        .collect();
    Ok(merge_attrs(&composed, &explicit))
}

fn resolve_style_item(
    expr: &Expr,
    prior: &[Attr],
    vnext: &VNextSyntax,
    static_styles: &BTreeMap<String, Vec<Attr>>,
) -> Result<Vec<Attr>, SyntaxError> {
    match expr {
        Expr::None(_) => Ok(Vec::new()),
        Expr::Ident(name, span) => {
            if let Some(decl) = vnext.param_styles.get(name.as_str()) {
                if !decl.params.is_empty() {
                    return Err(SyntaxError {
                        id: "syntax-style-args",
                        message: format!(
                            "parameterized style `{name}` requires arguments: `{name}(...)`"
                        ),
                        span: *span,
                    });
                }
                Ok(decl.attrs.clone())
            } else if let Some(rows) = static_styles.get(name.as_str()) {
                Ok(rows.clone())
            } else {
                Err(SyntaxError {
                    id: "syntax-unknown-style",
                    message: format!("unknown style `{name}`"),
                    span: *span,
                })
            }
        }
        Expr::Call(name, args, span) => {
            let Some(decl) = vnext.param_styles.get(name.as_str()) else {
                return Err(SyntaxError {
                    id: "syntax-unknown-style",
                    message: format!("unknown parameterized style `{name}`"),
                    span: *span,
                });
            };
            if args.len() != decl.params.len() {
                return Err(SyntaxError {
                    id: "syntax-style-args",
                    message: format!(
                        "style `{name}` expects {} argument(s), found {}",
                        decl.params.len(),
                        args.len()
                    ),
                    span: *span,
                });
            }
            let mut rows = decl.attrs.clone();
            for (p, arg) in decl.params.iter().zip(args).rev() {
                let bound = match &p.ty {
                    Some(ty) => Expr::Typed(Box::new(arg.clone()), ty.clone(), *span),
                    None => arg.clone(),
                };
                for r in &mut rows {
                    wrap_let_in_expr(&mut r.value, &p.name, &bound, p.span);
                }
            }
            Ok(rows)
        }
        Expr::Ternary(cond, yes, no, span) => {
            let yes_rows = resolve_style_item(yes, prior, vnext, static_styles)?;
            let no_rows = resolve_style_item(no, prior, vnext, static_styles)?;
            let mut names = BTreeSet::new();
            for r in yes_rows.iter().chain(&no_rows) {
                names.insert(r.name.clone());
            }
            let mut merged = Vec::new();
            for name in names {
                let a = yes_rows.iter().rfind(|r| r.name == name);
                let b = no_rows.iter().rfind(|r| r.name == name);
                let prev = prior.iter().rfind(|r| r.name == name);
                let is_state_row = name.starts_with(':');
                let (val, sp) = match (a, b) {
                    (Some(ra), Some(rb)) => {
                        if ra.value == rb.value || is_state_row {
                            (ra.value.clone(), ra.span)
                        } else {
                            (
                                Expr::Ternary(
                                    cond.clone(),
                                    Box::new(ra.value.clone()),
                                    Box::new(rb.value.clone()),
                                    *span,
                                ),
                                *span,
                            )
                        }
                    }
                    (Some(ra), None) => {
                        if prev.is_some_and(|p| p.value == ra.value) || is_state_row {
                            (ra.value.clone(), ra.span)
                        } else {
                            let fallback = prev
                                .map(|p| p.value.clone())
                                .unwrap_or_else(|| Expr::None(*span));
                            (
                                Expr::Ternary(
                                    cond.clone(),
                                    Box::new(ra.value.clone()),
                                    Box::new(fallback),
                                    *span,
                                ),
                                ra.span,
                            )
                        }
                    }
                    (None, Some(rb)) => {
                        if prev.is_some_and(|p| p.value == rb.value) || is_state_row {
                            (rb.value.clone(), rb.span)
                        } else {
                            let fallback = prev
                                .map(|p| p.value.clone())
                                .unwrap_or_else(|| Expr::None(*span));
                            (
                                Expr::Ternary(
                                    cond.clone(),
                                    Box::new(fallback),
                                    Box::new(rb.value.clone()),
                                    *span,
                                ),
                                rb.span,
                            )
                        }
                    }
                    (None, None) => continue,
                };
                merged.push(Attr {
                    name,
                    value: val,
                    span: sp,
                    written: true,
                });
            }
            Ok(merged)
        }
        other => Err(SyntaxError {
            id: "syntax-style-item",
            message: "expected a style name, `style(args...)`, `cond ? a : b`, or `none` inside `style=[...]`".into(),
            span: other.span(),
        }),
    }
}

/// Lower `@header`, `@sticky`, `@rows`, `@grid`, `@loading`, `@error`, `@footer`,
/// `@empty` sections on `list`.
fn lower_list_sections(
    list_attrs: &[Attr],
    children: &[Node],
    span: Span,
    instance: u32,
    lexical_defaults: &[Attr],
    vnext: &VNextSyntax,
    static_styles: &BTreeMap<String, Vec<Attr>>,
) -> Result<Vec<Node>, SyntaxError> {
    let mut header_nodes = Vec::new();
    let mut sticky_nodes = Vec::new();
    let mut row_nodes = Vec::new();
    let mut grid_section: Option<(Vec<Attr>, Vec<Node>, Span)> = None;
    let mut footer_nodes = Vec::new();
    let mut loading_nodes = Vec::new();
    let mut error_nodes = Vec::new();
    let mut empty_nodes = Vec::new();

    for ch in children {
        let Node::Element {
            tag,
            attrs,
            children: sec_children,
            span: sec_span,
            ..
        } = ch
        else {
            row_nodes.push(ch.clone());
            continue;
        };
        let Some(sec_name) = tag.strip_prefix(SECTION_TAG_PREFIX) else {
            row_nodes.push(ch.clone());
            continue;
        };
        let when_cond = attrs
            .iter()
            .find(|a| a.name == "__when")
            .map(|a| a.value.clone());
        let wrapped = |mut body: Vec<Node>| -> Vec<Node> {
            if let Some(cond) = when_cond.clone() {
                vec![Node::When {
                    tag: 0,
                    cond,
                    then: body,
                    otherwise: Vec::new(),
                    span: *sec_span,
                }]
            } else {
                std::mem::take(&mut body)
            }
        };
        match sec_name {
            "header" => header_nodes.extend(wrapped(sec_children.clone())),
            "sticky" => sticky_nodes.extend(wrapped(sec_children.clone())),
            "rows" => row_nodes.extend(wrapped(sec_children.clone())),
            "grid" => grid_section = Some((attrs.clone(), sec_children.clone(), *sec_span)),
            "loading" | "loading-more" => loading_nodes.extend(wrapped(sec_children.clone())),
            "error" | "error-more" => error_nodes.extend(wrapped(sec_children.clone())),
            "footer" => footer_nodes.extend(wrapped(sec_children.clone())),
            "empty" => empty_nodes.extend(wrapped(sec_children.clone())),
            _ => row_nodes.extend(wrapped(sec_children.clone())),
        }
    }

    let list_attrs = expand_style_list_attrs(list_attrs, vnext, static_styles)?;

    // Build main body: either CSS grid inside a `scroll` or native virtualized `list`.
    let main_body = if let Some((grid_attrs, grid_children, grid_span)) = grid_section {
        let cols = grid_attrs
            .iter()
            .find(|a| a.name == "columns")
            .and_then(|a| match a.value {
                Expr::Number(n, _) if n >= 1.0 => Some(n as usize),
                _ => None,
            })
            .unwrap_or(2);
        let template = vec!["minmax(0, 1fr)"; cols].join(" ");
        let mut view_attrs = vec![
            Attr {
                name: "display".into(),
                value: Expr::Str("grid".into(), grid_span),
                span: grid_span,
                written: false,
            },
            Attr {
                name: "grid-template-columns".into(),
                value: Expr::Str(template, grid_span),
                span: grid_span,
                written: false,
            },
        ];
        for a in grid_attrs {
            if a.name != "columns" && a.name != "__when" {
                view_attrs.push(a);
            }
        }
        let grid_box = Node::Element {
            tag: "view".into(),
            positional: Vec::new(),
            attrs: view_attrs,
            children: normalize_view_nodes(&grid_children, lexical_defaults, vnext, static_styles)?,
            span: grid_span,
            instance,
        };
        let mut scroll_children = Vec::new();
        scroll_children.extend(normalize_view_nodes(
            &header_nodes,
            lexical_defaults,
            vnext,
            static_styles,
        )?);
        scroll_children.push(grid_box);
        scroll_children.extend(normalize_view_nodes(
            &loading_nodes,
            lexical_defaults,
            vnext,
            static_styles,
        )?);
        scroll_children.extend(normalize_view_nodes(
            &error_nodes,
            lexical_defaults,
            vnext,
            static_styles,
        )?);
        scroll_children.extend(normalize_view_nodes(
            &footer_nodes,
            lexical_defaults,
            vnext,
            static_styles,
        )?);
        let scroll_attrs: Vec<Attr> = list_attrs
            .iter()
            .filter(|a| {
                !matches!(
                    a.name.as_str(),
                    "virtualized" | "listStyle" | "estimated-item-height"
                )
            })
            .cloned()
            .collect();
        let scroller = Node::Element {
            tag: "scroll".into(),
            positional: Vec::new(),
            attrs: scroll_attrs,
            children: vec![Node::Element {
                tag: "column".into(),
                positional: Vec::new(),
                attrs: Vec::new(),
                children: scroll_children,
                span,
                instance,
            }],
            span,
            instance,
        };
        if sticky_nodes.is_empty() {
            vec![scroller]
        } else {
            let mut col_children =
                normalize_view_nodes(&sticky_nodes, lexical_defaults, vnext, static_styles)?;
            col_children.push(scroller);
            vec![Node::Element {
                tag: "column".into(),
                positional: Vec::new(),
                attrs: vec![
                    Attr {
                        name: "flex".into(),
                        value: Expr::Number(1.0, span),
                        span,
                        written: false,
                    },
                    Attr {
                        name: "min-height".into(),
                        value: Expr::Number(0.0, span),
                        span,
                        written: false,
                    },
                ],
                children: col_children,
                span,
                instance,
            }]
        }
    } else {
        // Native `list` with outer header/sticky/loading/error/footer wrapper so
        // virtualized `list` keeps its single keyed `for` intact!
        let mut norm_rows =
            normalize_view_nodes(&row_nodes, lexical_defaults, vnext, static_styles)?;
        // If `@empty` was provided and `@rows` has a `Node::Each`, wrap `list` in empty check.
        let list_node = Node::Element {
            tag: "list".into(),
            positional: Vec::new(),
            attrs: list_attrs,
            children: std::mem::take(&mut norm_rows),
            span,
            instance,
        };
        let list_or_empty = if !empty_nodes.is_empty() {
            if let Some(Node::Each { list, .. }) = row_nodes.first() {
                Node::When {
                    tag: 0,
                    cond: Expr::Binary(
                        crate::BinOp::Eq,
                        Box::new(Expr::Call("length".into(), vec![list.clone()], span)),
                        Box::new(Expr::Number(0.0, span)),
                        span,
                    ),
                    then: normalize_view_nodes(
                        &empty_nodes,
                        lexical_defaults,
                        vnext,
                        static_styles,
                    )?,
                    otherwise: vec![list_node],
                    span,
                }
            } else {
                list_node
            }
        } else {
            list_node
        };

        let has_chrome_rows = !header_nodes.is_empty()
            || !sticky_nodes.is_empty()
            || !loading_nodes.is_empty()
            || !error_nodes.is_empty()
            || !footer_nodes.is_empty();
        if !has_chrome_rows {
            vec![list_or_empty]
        } else {
            let mut col = Vec::new();
            col.extend(normalize_view_nodes(
                &header_nodes,
                lexical_defaults,
                vnext,
                static_styles,
            )?);
            col.extend(normalize_view_nodes(
                &sticky_nodes,
                lexical_defaults,
                vnext,
                static_styles,
            )?);
            col.push(list_or_empty);
            col.extend(normalize_view_nodes(
                &loading_nodes,
                lexical_defaults,
                vnext,
                static_styles,
            )?);
            col.extend(normalize_view_nodes(
                &error_nodes,
                lexical_defaults,
                vnext,
                static_styles,
            )?);
            col.extend(normalize_view_nodes(
                &footer_nodes,
                lexical_defaults,
                vnext,
                static_styles,
            )?);
            vec![Node::Element {
                tag: "column".into(),
                positional: Vec::new(),
                attrs: vec![
                    Attr {
                        name: "flex".into(),
                        value: Expr::Number(1.0, span),
                        span,
                        written: false,
                    },
                    Attr {
                        name: "min-height".into(),
                        value: Expr::Number(0.0, span),
                        span,
                        written: false,
                    },
                ],
                children: col,
                span,
                instance,
            }]
        }
    };

    Ok(main_body)
}

/// Derive a composite accessible label from descendant `text` nodes for `a11y-merge=true`.
fn collect_merged_label(children: &[Node], span: Span) -> Option<Expr> {
    let mut parts: Vec<Expr> = Vec::new();
    for n in Node::walk(children) {
        if let Node::Element {
            tag, positional, ..
        } = n
        {
            if tag == "text" {
                if let Some(first) = positional.first() {
                    parts.push(first.clone());
                }
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return Some(parts.remove(0));
    }
    let mut tpl = Vec::with_capacity(parts.len() * 2);
    for (i, expr) in parts.into_iter().enumerate() {
        if i > 0 {
            tpl.push(TemplatePart::Text(", ".into()));
        }
        tpl.push(TemplatePart::Expr(expr));
    }
    Some(Expr::Template(tpl, span))
}

/// Apply pure upward `chrome` declarations to the route component's root element.
pub(super) fn apply_chrome(view: &mut [Node], chrome: &ChromeDecl, comp_name: &str) {
    let Some(Node::Element {
        attrs, children, ..
    }) = view.first_mut()
    else {
        return;
    };
    if let Some(title) = &chrome.title {
        let has_head = children
            .iter()
            .any(|n| matches!(n, Node::Element { tag, .. } if tag == "head"));
        if !has_head {
            children.insert(
                0,
                Node::Element {
                    tag: "head".into(),
                    positional: Vec::new(),
                    attrs: vec![Attr {
                        name: "title".into(),
                        value: title.clone(),
                        span: chrome.span,
                        written: true,
                    }],
                    children: Vec::new(),
                    span: chrome.span,
                    instance: 0,
                },
            );
        }
    }
    if let Some(tab_bar) = &chrome.tab_bar {
        if !attrs.iter().any(|a| a.name == "data-chrome-tab-bar") {
            let value = match tab_bar {
                Expr::Bool(b, sp) => Expr::Str(if *b { "true" } else { "false" }.into(), *sp),
                other => Expr::Ternary(
                    Box::new(other.clone()),
                    Box::new(Expr::Str("true".into(), chrome.span)),
                    Box::new(Expr::Str("false".into(), chrome.span)),
                    chrome.span,
                ),
            };
            attrs.push(Attr {
                name: "data-chrome-tab-bar".into(),
                value,
                span: chrome.span,
                written: false,
            });
        }
    }
    if let Some(bar) = &chrome.bar {
        if !attrs.iter().any(|a| a.name == "navigationBar") {
            attrs.push(Attr {
                name: "navigationBar".into(),
                value: bar.clone(),
                span: chrome.span,
                written: true,
            });
        }
    }
    if chrome.scroll_edge_primary && !attrs.iter().any(|a| a.name == "navigationScroll") {
        let default_id = format!("primary-scroll-{}", comp_name.to_ascii_lowercase());
        if let Some(scroll_id) = ensure_primary_scroll_id(children, &default_id, chrome.span) {
            attrs.push(Attr {
                name: "navigationScroll".into(),
                value: scroll_id,
                span: chrome.span,
                written: true,
            });
        }
    }
}

fn ensure_primary_scroll_id(nodes: &mut [Node], default_id: &str, span: Span) -> Option<Expr> {
    for n in nodes {
        match n {
            Node::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                if matches!(tag.as_str(), "scroll" | "list") {
                    if let Some(existing) = attrs.iter().find(|a| a.name == "id") {
                        return Some(existing.value.clone());
                    }
                    let id_expr = Expr::Str(default_id.to_string(), span);
                    attrs.push(Attr {
                        name: "id".into(),
                        value: id_expr.clone(),
                        span,
                        written: false,
                    });
                    return Some(id_expr);
                }
                if let Some(found) = ensure_primary_scroll_id(children, default_id, span) {
                    return Some(found);
                }
            }
            Node::When {
                then, otherwise, ..
            } => {
                if let Some(found) = ensure_primary_scroll_id(then, default_id, span) {
                    return Some(found);
                }
                if let Some(found) = ensure_primary_scroll_id(otherwise, default_id, span) {
                    return Some(found);
                }
            }
            Node::Match { some, none, .. } => {
                if let Some(found) = ensure_primary_scroll_id(&mut some.1, default_id, span) {
                    return Some(found);
                }
                if let Some(found) = ensure_primary_scroll_id(none, default_id, span) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}
