//! LLP 1231.001 direct-PIC expression allowlist, honest `style when` dispatch (`H031`),
//! and typed `PreviewDecl` desugaring helpers.

use super::body::emit_view_node;
use super::expr_emit::{emit_expr_plain_into, escape_str};
use super::{CompCtx, Emitter};
use contract_slate::cst::*;
use contract_slate::SlateDiag;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StyleWhenKind {
    ReducedMotion,
    SchemeDark,
    SchemeLight,
    Unsupported,
}

pub(super) fn classify_style_when(cond: &Expr) -> StyleWhenKind {
    let is_env_field = |e: &Expr, want: &str| {
        matches!(
            e,
            Expr::Field { base, field, optional: false, .. }
                if field == want && matches!(base.as_ref(), Expr::Ident(n, _) if n == "env")
        )
    };
    if is_env_field(cond, "reducedMotion") {
        return StyleWhenKind::ReducedMotion;
    }
    if let Expr::Binary {
        op: BinOp::Eq,
        left,
        right,
        ..
    } = cond
    {
        if (is_env_field(left, "reducedMotion") && matches!(right.as_ref(), Expr::Bool(true, _)))
            || (is_env_field(right, "reducedMotion")
                && matches!(left.as_ref(), Expr::Bool(true, _)))
        {
            return StyleWhenKind::ReducedMotion;
        }
        let scheme_str = if is_env_field(left, "scheme") {
            match right.as_ref() {
                Expr::Str(s, _) => Some(s.as_str()),
                _ => None,
            }
        } else if is_env_field(right, "scheme") {
            match left.as_ref() {
                Expr::Str(s, _) => Some(s.as_str()),
                _ => None,
            }
        } else {
            None
        };
        if let Some("dark") = scheme_str {
            return StyleWhenKind::SchemeDark;
        }
        if let Some("light") = scheme_str {
            return StyleWhenKind::SchemeLight;
        }
    }
    StyleWhenKind::Unsupported
}

fn literal_color_text(e: &Expr) -> Option<&str> {
    match e {
        Expr::HexColor(c, _) => Some(c.as_str()),
        Expr::Str(s, _) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    }
}

pub(super) fn check_style_when_blocks(st: &StyleDecl, diags: &mut Vec<SlateDiag>) {
    let base_lits: BTreeMap<&str, Option<&str>> = st
        .props
        .iter()
        .map(|(k, v, _)| (k.as_str(), literal_color_text(v)))
        .collect();
    for (cond, props) in &st.when_blocks {
        match classify_style_when(cond) {
            StyleWhenKind::ReducedMotion => {}
            StyleWhenKind::SchemeDark | StyleWhenKind::SchemeLight => {
                for (pk, pv, psp) in props {
                    let Some(_) = literal_color_text(pv) else {
                        diags.push(SlateDiag::new(
                            "H031",
                            format!(
                                "`when env.scheme` inside `style {}` requires a literal color value for `{pk}` so it folds to `light-dark(<light>, <dark>)` (`LLP 1231.001` D2)",
                                st.name
                            ),
                            *psp,
                        ));
                        continue;
                    };
                    match base_lits.get(pk.as_str()) {
                        Some(Some(_)) => {}
                        _ => {
                            diags.push(SlateDiag::new(
                                "H031",
                                format!(
                                    "`when env.scheme` property `{pk}` in `style {}` must pair with a literal base `{pk}` property on the same style (`LLP 1231.001` D2)",
                                    st.name
                                ),
                                *psp,
                            ));
                        }
                    }
                }
            }
            StyleWhenKind::Unsupported => {
                diags.push(SlateDiag::new(
                    "H031",
                    format!(
                        "unsupported `when` predicate inside `style {}`; supported predicates are `env.reducedMotion` and `env.scheme == \"dark\"|\"light\"` (`LLP 1231.001` D2)",
                        st.name
                    ),
                    cond.span(),
                ));
            }
        }
    }
}

pub(super) fn collect_scheme_folds(st: &StyleDecl) -> BTreeMap<String, String> {
    let mut base_lits: BTreeMap<&str, &str> = BTreeMap::new();
    for (k, v, _) in &st.props {
        if let Some(lit) = literal_color_text(v) {
            base_lits.insert(k.as_str(), lit);
        }
    }
    let mut folded = BTreeMap::new();
    for (cond, props) in &st.when_blocks {
        let kind = classify_style_when(cond);
        if !matches!(kind, StyleWhenKind::SchemeDark | StyleWhenKind::SchemeLight) {
            continue;
        }
        for (pk, pv, _) in props {
            if let (Some(&base_lit), Some(when_lit)) =
                (base_lits.get(pk.as_str()), literal_color_text(pv))
            {
                let pair = match kind {
                    StyleWhenKind::SchemeDark => format!("light-dark({base_lit}, {when_lit})"),
                    StyleWhenKind::SchemeLight => format!("light-dark({when_lit}, {base_lit})"),
                    _ => continue,
                };
                folded.insert(pk.clone(), pair);
            }
        }
    }
    folded
}

pub(super) fn component_is_direct_pic_supported(c: &ComponentDecl) -> bool {
    for st in &c.states {
        if !expr_is_direct_pic_supported(&st.init) {
            return false;
        }
    }
    for drv in &c.derives {
        if !expr_is_direct_pic_supported(&drv.expr) {
            return false;
        }
    }
    for def in &c.defs {
        if let Some(g) = &def.when_guard {
            if !expr_is_direct_pic_supported(g) {
                return false;
            }
        }
        if !def.body.iter().all(stmt_is_direct_pic_supported) {
            return false;
        }
    }
    for frag in &c.fragments {
        if !view_is_direct_pic_supported(&frag.view) {
            return false;
        }
    }
    view_is_direct_pic_supported(&c.view)
}

fn match_pat_is_direct_pic_supported(pat: &MatchPattern) -> bool {
    matches!(
        pat,
        MatchPattern::Wildcard(_)
            | MatchPattern::Int(_, _)
            | MatchPattern::Str(_, _)
            | MatchPattern::StrOr(_, _)
            | MatchPattern::Bool(_, _)
            | MatchPattern::Null(_)
    )
}

fn expr_is_direct_pic_supported(e: &Expr) -> bool {
    match e {
        Expr::Int(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::Str(..)
        | Expr::Null(..)
        | Expr::Ident(..)
        | Expr::HexColor(..)
        | Expr::UnitLit(..)
        | Expr::Anchor(..) => true,
        Expr::Hole(_) => false,
        Expr::Interpolated(parts, _) => parts.iter().all(expr_is_direct_pic_supported),
        Expr::Unary { expr, .. } => expr_is_direct_pic_supported(expr),
        Expr::Binary { left, right, .. } | Expr::Coalesce { left, right, .. } => {
            expr_is_direct_pic_supported(left) && expr_is_direct_pic_supported(right)
        }
        Expr::Ternary { cond, yes, no, .. } => {
            expr_is_direct_pic_supported(cond)
                && expr_is_direct_pic_supported(yes)
                && expr_is_direct_pic_supported(no)
        }
        Expr::Field {
            base,
            field,
            optional,
            ..
        } => {
            !optional
                && matches!(
                    field.as_str(),
                    "length" | "scalars" | "utf16Length" | "utf8Bytes"
                )
                && expr_is_direct_pic_supported(base)
        }
        Expr::Call { callee, args, .. } => {
            matches!(
                callee.as_ref(),
                Expr::Ident(n, _)
                    if matches!(
                        n.as_str(),
                        "trim"
                            | "clamp"
                            | "round"
                            | "IntToFloat"
                            | "truncToInt"
                            | "roundToInt"
                            | "floorToInt"
                            | "light-dark"
                    )
            ) && args.iter().all(expr_is_direct_pic_supported)
        }
        Expr::List { items, .. } => items.iter().all(expr_is_direct_pic_supported),
        Expr::Match { subject, arms, .. } => {
            expr_is_direct_pic_supported(subject)
                && arms.iter().all(|(p, b)| {
                    match_pat_is_direct_pic_supported(p) && expr_is_direct_pic_supported(b)
                })
        }
        Expr::NamedArg { value, .. } => expr_is_direct_pic_supported(value),
        Expr::Index { .. } | Expr::With { .. } | Expr::Lambda { .. } | Expr::Record { .. } => false,
    }
}

fn stmt_is_direct_pic_supported(s: &Stmt) -> bool {
    match s {
        Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } => expr_is_direct_pic_supported(expr),
        Stmt::If {
            cond,
            then_body,
            elif_branches,
            else_body,
            ..
        } => {
            expr_is_direct_pic_supported(cond)
                && then_body.iter().all(stmt_is_direct_pic_supported)
                && elif_branches.iter().all(|(c, b)| {
                    expr_is_direct_pic_supported(c) && b.iter().all(stmt_is_direct_pic_supported)
                })
                && else_body.iter().all(stmt_is_direct_pic_supported)
        }
        Stmt::IfLet {
            expr,
            then_body,
            else_body,
            ..
        } => {
            expr_is_direct_pic_supported(expr)
                && then_body.iter().all(stmt_is_direct_pic_supported)
                && else_body.iter().all(stmt_is_direct_pic_supported)
        }
        Stmt::Match { subject, arms, .. } => {
            expr_is_direct_pic_supported(subject)
                && arms.iter().all(|(p, b)| {
                    match_pat_is_direct_pic_supported(p)
                        && b.iter().all(stmt_is_direct_pic_supported)
                })
        }
        Stmt::Return { expr, .. } => expr.as_ref().is_none_or(expr_is_direct_pic_supported),
        Stmt::Focus { .. } | Stmt::Abort { .. } => true,
        Stmt::Emit { args, .. } => args.iter().all(expr_is_direct_pic_supported),
        Stmt::Send { .. }
        | Stmt::Go { .. }
        | Stmt::Back { .. }
        | Stmt::Reload { .. }
        | Stmt::Reset { .. }
        | Stmt::Expr { .. } => false,
    }
}

fn view_is_direct_pic_supported(nodes: &[ViewNode]) -> bool {
    for n in nodes {
        match n {
            ViewNode::Element {
                tag,
                attrs,
                inline_content,
                children,
                ..
            } => {
                if matches!(
                    tag.as_str(),
                    "svg"
                        | "path"
                        | "circle"
                        | "rect"
                        | "line"
                        | "canvas"
                        | "video"
                        | "audio"
                        | "list"
                        | "scroll"
                        | "remote-surface"
                        | "widget-surface"
                        | "link"
                        | "time"
                        | "markdown"
                        | "outlet"
                        | "table"
                        | "iframe"
                        | "image"
                        | "img"
                        | "picture"
                        | "dialog"
                        | "select"
                        | "textarea"
                        | "progress"
                ) {
                    return false;
                }
                for a in attrs {
                    if matches!(a.name.as_str(), "style" | "font" | "box-shadow" | "shadow")
                        || !expr_is_direct_pic_supported(&a.value)
                    {
                        return false;
                    }
                }
                if !inline_content
                    .as_ref()
                    .is_none_or(expr_is_direct_pic_supported)
                {
                    return false;
                }
                if !view_is_direct_pic_supported(children) {
                    return false;
                }
            }
            ViewNode::ComponentUse {
                attrs, children, ..
            } => {
                if !attrs.iter().all(|a| expr_is_direct_pic_supported(&a.value))
                    || !view_is_direct_pic_supported(children)
                {
                    return false;
                }
            }
            ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                if !expr_is_direct_pic_supported(cond)
                    || !view_is_direct_pic_supported(then_children)
                    || !elif_branches.iter().all(|(c, b)| {
                        expr_is_direct_pic_supported(c) && view_is_direct_pic_supported(b)
                    })
                    || !view_is_direct_pic_supported(else_children)
                {
                    return false;
                }
            }
            ViewNode::IfLet {
                expr,
                then_children,
                else_children,
                ..
            } => {
                if !expr_is_direct_pic_supported(expr)
                    || !view_is_direct_pic_supported(then_children)
                    || !view_is_direct_pic_supported(else_children)
                {
                    return false;
                }
            }
            ViewNode::Match { subject, arms, .. } => {
                if !expr_is_direct_pic_supported(subject)
                    || !arms.iter().all(|(p, b)| {
                        match_pat_is_direct_pic_supported(p) && view_is_direct_pic_supported(b)
                    })
                {
                    return false;
                }
            }
            ViewNode::For {
                list,
                key,
                body,
                empty,
                ..
            } => {
                if !expr_is_direct_pic_supported(list)
                    || !key.as_ref().is_none_or(expr_is_direct_pic_supported)
                    || !view_is_direct_pic_supported(body)
                    || !view_is_direct_pic_supported(empty)
                {
                    return false;
                }
            }
            ViewNode::Let { expr, .. } => {
                if !expr_is_direct_pic_supported(expr) {
                    return false;
                }
            }
            ViewNode::WithStyle { attrs, body, .. } => {
                if !attrs.iter().all(|a| expr_is_direct_pic_supported(&a.value))
                    || !view_is_direct_pic_supported(body)
                {
                    return false;
                }
            }
            ViewNode::Hole(_)
            | ViewNode::Chrome { .. }
            | ViewNode::SlotOutlet { .. }
            | ViewNode::SlotFill { .. } => return false,
        }
    }
    true
}

pub(super) fn emit_preview_decl(em: &mut Emitter<'_>, p: &PreviewDecl) {
    let ln = em.line_of(p.span.start);
    let mut header = format!("preview \"{}\"", escape_str(&p.name));
    if !p.options.is_empty() {
        let opts: Vec<String> = p
            .options
            .iter()
            .map(|a| {
                let mut buf = em.new_buf(0);
                emit_expr_plain_into(&mut buf, &a.value, false);
                format!("{}={}", a.name, buf.text)
            })
            .collect();
        header.push_str(&format!("({})", opts.join(", ")));
    }
    header.push_str(" {");
    em.push_line(ln, 0, &header);
    if !p.provides.is_empty() {
        em.push_line(ln, 1, "provide {");
        for (k, v, sp) in &p.provides {
            let mut buf = em.new_buf(2);
            buf.push_str(&format!("{k} = "));
            emit_expr_plain_into(&mut buf, v, false);
            em.push_buf(em.line_of(sp.start), 2, buf);
        }
        em.push_line(ln, 1, "}");
    }
    let ctx = CompCtx::default();
    let bound = BTreeSet::new();
    for node in &p.body {
        emit_view_node(em, node, &ctx, &bound, 1);
    }
    em.push_line(ln, 0, "}");
}
