//! Statement, view, type, and expression desugaring for Contract Slate v1
//! (`LLP 1229.005` D1–D5): full lexical binder shadowing, nearest-ancestor `with style`,
//! checked `int`/`float`, typed `light-dark(...)`, 6-phase `load` & 2-axis `send` status
//! intrinsics, and `O(N)` per-token span origin recording.

use super::*;

pub(super) fn emit_stmt_list(
    em: &mut Emitter<'_>,
    stmts: &[Stmt],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    indent: usize,
) {
    let mut local_bound = bound.clone();
    for stmt in stmts {
        emit_stmt(em, stmt, ctx, &local_bound, indent);
        if let Stmt::Let { name, .. } = stmt {
            local_bound.insert(name.clone());
        }
    }
}

pub(super) fn emit_stmt(
    em: &mut Emitter<'_>,
    stmt: &Stmt,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    indent: usize,
) {
    match stmt {
        Stmt::Let {
            name, expr, span, ..
        } => {
            let ln = em.line_of(span.start);
            let kw = if is_collection_write(expr, &ctx.collections, bound) {
                "write"
            } else {
                "let"
            };
            let mut buf = em.new_buf(indent);
            buf.push_str(&format!("{kw} {name} = "));
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            em.push_buf(ln, indent, buf);
        }
        Stmt::Assign { target, expr, span } => {
            let mut buf = em.new_buf(indent);
            buf.push_str(&format!("{target} = "));
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            em.push_buf(em.line_of(span.start), indent, buf);
        }
        Stmt::If {
            cond,
            then_body,
            elif_branches,
            else_body,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_str("if ");
            emit_expr_into(&mut buf, cond, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            emit_stmt_list(em, then_body, ctx, bound, indent + 1);
            for (ec, eb) in elif_branches {
                let mut ebuf = em.new_buf(indent);
                ebuf.push_str("} else if ");
                emit_expr_into(&mut ebuf, ec, ctx, bound, false);
                ebuf.push_str(" {");
                em.push_buf(em.line_of(ec.span().start), indent, ebuf);
                emit_stmt_list(em, eb, ctx, bound, indent + 1);
            }
            if !else_body.is_empty() {
                em.push_cont(indent, "} else {");
                emit_stmt_list(em, else_body, ctx, bound, indent + 1);
            }
            em.push_close(indent);
        }
        Stmt::IfLet {
            name,
            expr,
            then_body,
            else_body,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_str("match ");
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            em.push_cont(indent + 1, &format!("case some({name}) {{"));
            let mut inner = bound.clone();
            inner.insert(name.clone());
            emit_stmt_list(em, then_body, ctx, &inner, indent + 2);
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            emit_stmt_list(em, else_body, ctx, bound, indent + 2);
            em.push_close(indent + 1);
            em.push_close(indent);
        }
        Stmt::Match {
            subject,
            arms,
            span,
        } => {
            let ln = em.line_of(span.start);
            if let Some(handle) = match_handle_kind(subject, ctx, bound) {
                emit_handle_match_stmt(em, handle, arms, ctx, bound, ln, indent);
                return;
            }
            let mut buf = em.new_buf(indent);
            buf.push_str("match ");
            emit_expr_into(&mut buf, subject, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            for (pat, body) in arms {
                em.push_cont(indent + 1, &format!("case {} {{", emit_pattern(pat)));
                let mut inner = bound.clone();
                collect_pattern_binders(pat, &mut inner);
                emit_stmt_list(em, body, ctx, &inner, indent + 2);
                em.push_close(indent + 1);
            }
            em.push_close(indent);
        }
        Stmt::Send {
            slot,
            source,
            args,
            span,
        } => {
            let ln = em.line_of(span.start);
            if let Some(src_name) = source {
                let mut buf = em.new_buf(indent);
                buf.push_str(&format!("send {slot} = {src_name}("));
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    emit_expr_into(&mut buf, a, ctx, bound, false);
                }
                buf.push_char(')');
                em.push_buf(ln, indent, buf);
            } else if let Some(sd) = ctx.sends.get(slot) {
                let mut subst = BTreeMap::new();
                for ((pname, _), arg) in sd.params.iter().zip(args.iter()) {
                    subst.insert(pname.clone(), emit_expr(arg, ctx, bound, false));
                }
                let call_args: Vec<String> = if sd.args.is_empty() && !args.is_empty() {
                    args.iter()
                        .map(|a| emit_expr(a, ctx, bound, false))
                        .collect()
                } else {
                    sd.args
                        .iter()
                        .map(|a| emit_expr_with_subst(a, ctx, bound, false, &subst))
                        .collect()
                };
                em.push_line(
                    ln,
                    indent,
                    &format!("send {slot} = {}({})", sd.source, call_args.join(", ")),
                );
            }
        }
        Stmt::Emit { event, args, span } => {
            let mut buf = em.new_buf(indent);
            buf.push_str(&format!("{event}("));
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    buf.push_str(", ");
                }
                emit_expr_into(&mut buf, a, ctx, bound, false);
            }
            buf.push_char(')');
            em.push_buf(em.line_of(span.start), indent, buf);
        }
        Stmt::Go {
            target,
            args,
            replace,
            span,
        } => {
            let ln = em.line_of(span.start);
            let (nav, route_name) = if let Some((n, r)) = target.split_once('.') {
                (n.to_string(), r.to_string())
            } else {
                (
                    ctx.nav_name.clone().unwrap_or_else(|| "nav".into()),
                    target.clone(),
                )
            };
            let op = if *replace {
                "replace"
            } else if args.is_empty() {
                "go"
            } else {
                "push"
            };
            let mut path_args = vec![format!("\"{}\"", escape_str(&route_name))];
            for a in args {
                match a {
                    Expr::NamedArg { value, .. } => {
                        path_args.push(emit_expr(value, ctx, bound, false))
                    }
                    other => path_args.push(emit_expr(other, ctx, bound, false)),
                }
            }
            em.push_line(
                ln,
                indent,
                &format!("{nav} = {op}({nav}, path({}))", path_args.join(", ")),
            );
        }
        Stmt::Back { span } => {
            let nav = ctx.nav_name.as_deref().unwrap_or("nav");
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("{nav} = back({nav})"),
            );
        }
        Stmt::Reload { target, span } => {
            em.push_line(em.line_of(span.start), indent, &format!("refresh {target}"));
        }
        Stmt::Reset { target, span } => {
            em.push_line(em.line_of(span.start), indent, &format!("reset {target}"));
        }
        Stmt::Focus { anchor, span } => {
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("focus(\"{}\")", escape_str(anchor)),
            );
        }
        Stmt::Return { span, .. } => {
            em.push_line(em.line_of(span.start), indent, "__slate_return()");
        }
        Stmt::Abort { span } => {
            em.push_line(em.line_of(span.start), indent, "__slate_abort()");
        }
        Stmt::Expr { expr, span } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            if is_collection_write(expr, &ctx.collections, bound) {
                buf.push_str("write _ = ");
            }
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            em.push_buf(ln, indent, buf);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum HandleKind<'a> {
    Load(&'a str),
    Send(&'a str),
}

pub(super) fn match_handle_kind<'a>(
    subject: &'a Expr,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
) -> Option<HandleKind<'a>> {
    let Expr::Ident(n, _) = subject else {
        return None;
    };
    if bound.contains(n) {
        return None;
    }
    if ctx.loads.contains_key(n) {
        Some(HandleKind::Load(n))
    } else if ctx.sends.contains_key(n) {
        Some(HandleKind::Send(n))
    } else {
        None
    }
}

pub(super) fn handle_arm_condition(handle: HandleKind<'_>, pat: &MatchPattern) -> Option<String> {
    match (handle, pat) {
        (_, MatchPattern::Wildcard(_)) => None,
        (HandleKind::Load(n), MatchPattern::Outcome { tag, .. }) => match tag.as_str() {
            "idle" => Some(format!("__res_phase({n}, __i53(0))")),
            "pending" => Some(format!("__res_phase({n}, __i53(1))")),
            "refreshing" => Some(format!("__res_phase({n}, __i53(2))")),
            "fresh" => Some(format!("__res_phase({n}, __i53(3))")),
            "failed" | "err" => Some(format!("__res_phase({n}, __i53(4))")),
            "stale" => Some(format!("__res_phase({n}, __i53(5))")),
            "ok" => Some(format!(
                "(__res_phase({n}, __i53(3)) || __res_phase({n}, __i53(2)) || __res_phase({n}, __i53(5)))"
            )),
            _ => None,
        },
        (HandleKind::Send(n), MatchPattern::Outcome { tag, .. }) => match tag.as_str() {
            "idle" => Some(format!("__mut_phase({n}, __i53(0))")),
            "pending" => Some(format!("__mut_phase({n}, __i53(1))")),
            "ok" => Some(format!("__mut_phase({n}, __i53(2))")),
            "failed" | "err" => Some(format!("__mut_phase({n}, __i53(3))")),
            _ => None,
        },
        _ => None,
    }
}

fn emit_handle_match_stmt(
    em: &mut Emitter<'_>,
    handle: HandleKind<'_>,
    arms: &[(MatchPattern, Vec<Stmt>)],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    ln: u32,
    indent: usize,
) {
    let mut opened = false;
    for (idx, (pat, body)) in arms.iter().enumerate() {
        let cond = handle_arm_condition(handle, pat);
        let is_last = idx + 1 == arms.len();
        if let Some(c) = &cond {
            if !opened {
                em.push_line(ln, indent, &format!("if {c} {{"));
                opened = true;
            } else {
                em.push_cont(indent, &format!("}} else if {c} {{"));
            }
        } else if opened {
            em.push_cont(indent, "} else {");
        }
        let inner_indent = if opened { indent + 1 } else { indent };
        let mut inner = bound.clone();
        collect_pattern_binders(pat, &mut inner);
        emit_handle_arm_stmt_body(em, handle, pat, body, ctx, &inner, ln, inner_indent);
        if is_last && opened {
            em.push_close(indent);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_handle_arm_stmt_body(
    em: &mut Emitter<'_>,
    handle: HandleKind<'_>,
    pat: &MatchPattern,
    body: &[Stmt],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    _ln: u32,
    indent: usize,
) {
    if let MatchPattern::Outcome { tag, binders, .. } = pat {
        let wants_val = matches!(tag.as_str(), "ok" | "fresh" | "refreshing" | "stale")
            && binders.first().is_some_and(|b| b != "_");
        let err_binder = if tag == "stale" {
            binders.get(1).filter(|b| b.as_str() != "_")
        } else if matches!(tag.as_str(), "err" | "failed") {
            binders.first().filter(|b| b.as_str() != "_")
        } else {
            None
        };
        let handle_name = match handle {
            HandleKind::Load(n) | HandleKind::Send(n) => n,
        };
        if let Some(eb) = err_binder {
            em.push_cont(indent, &format!("match failure({handle_name}) {{"));
            em.push_cont(indent + 1, &format!("case some({eb}) {{"));
            if wants_val {
                let vb = &binders[0];
                let opt_expr = match handle {
                    HandleKind::Load(n) => format!("__res_current({n})"),
                    HandleKind::Send(n) => n.to_string(),
                };
                em.push_cont(indent + 2, &format!("match {opt_expr} {{"));
                em.push_cont(indent + 3, &format!("case some({vb}) {{"));
                emit_stmt_list(em, body, ctx, bound, indent + 4);
                em.push_close(indent + 3);
                em.push_cont(indent + 3, "case none {");
                em.push_close(indent + 3);
                em.push_close(indent + 2);
            } else {
                emit_stmt_list(em, body, ctx, bound, indent + 2);
            }
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            em.push_close(indent + 1);
            em.push_close(indent);
            return;
        }
        if wants_val {
            let vb = &binders[0];
            let opt_expr = match handle {
                HandleKind::Load(n) => format!("__res_current({n})"),
                HandleKind::Send(n) => n.to_string(),
            };
            em.push_cont(indent, &format!("match {opt_expr} {{"));
            em.push_cont(indent + 1, &format!("case some({vb}) {{"));
            emit_stmt_list(em, body, ctx, bound, indent + 2);
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            em.push_close(indent + 1);
            em.push_close(indent);
            return;
        }
    }
    emit_stmt_list(em, body, ctx, bound, indent);
}

fn emit_handle_match_view(
    em: &mut Emitter<'_>,
    handle: HandleKind<'_>,
    arms: &[(MatchPattern, Vec<ViewNode>)],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    ln: u32,
    indent: usize,
) {
    let mut opened = false;
    for (idx, (pat, body)) in arms.iter().enumerate() {
        let cond = handle_arm_condition(handle, pat);
        let is_last = idx + 1 == arms.len();
        if let Some(c) = &cond {
            if !opened {
                em.push_line(ln, indent, &format!("if {c} {{"));
                opened = true;
            } else {
                em.push_cont(indent, &format!("}} else if {c} {{"));
            }
        } else if opened {
            em.push_cont(indent, "} else {");
        }
        let inner_indent = if opened { indent + 1 } else { indent };
        let mut inner = bound.clone();
        collect_pattern_binders(pat, &mut inner);
        emit_handle_arm_view_body(em, handle, pat, body, ctx, &inner, ln, inner_indent);
        if is_last && opened {
            em.push_close(indent);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_handle_arm_view_body(
    em: &mut Emitter<'_>,
    handle: HandleKind<'_>,
    pat: &MatchPattern,
    body: &[ViewNode],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    _ln: u32,
    indent: usize,
) {
    if let MatchPattern::Outcome { tag, binders, .. } = pat {
        let wants_val = matches!(tag.as_str(), "ok" | "fresh" | "refreshing" | "stale")
            && binders.first().is_some_and(|b| b != "_");
        let err_binder = if tag == "stale" {
            binders.get(1).filter(|b| b.as_str() != "_")
        } else if matches!(tag.as_str(), "err" | "failed") {
            binders.first().filter(|b| b.as_str() != "_")
        } else {
            None
        };
        let handle_name = match handle {
            HandleKind::Load(n) | HandleKind::Send(n) => n,
        };
        if let Some(eb) = err_binder {
            em.push_cont(indent, &format!("match failure({handle_name}) {{"));
            em.push_cont(indent + 1, &format!("case some({eb}) {{"));
            if wants_val {
                let vb = &binders[0];
                let opt_expr = match handle {
                    HandleKind::Load(n) => format!("__res_current({n})"),
                    HandleKind::Send(n) => n.to_string(),
                };
                em.push_cont(indent + 2, &format!("match {opt_expr} {{"));
                em.push_cont(indent + 3, &format!("case some({vb}) {{"));
                emit_view_list(em, body, ctx, bound, indent + 4);
                em.push_close(indent + 3);
                em.push_cont(indent + 3, "case none {");
                em.push_close(indent + 3);
                em.push_close(indent + 2);
            } else {
                emit_view_list(em, body, ctx, bound, indent + 2);
            }
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            em.push_close(indent + 1);
            em.push_close(indent);
            return;
        }
        if wants_val {
            let vb = &binders[0];
            let opt_expr = match handle {
                HandleKind::Load(n) => format!("__res_current({n})"),
                HandleKind::Send(n) => n.to_string(),
            };
            em.push_cont(indent, &format!("match {opt_expr} {{"));
            em.push_cont(indent + 1, &format!("case some({vb}) {{"));
            emit_view_list(em, body, ctx, bound, indent + 2);
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            em.push_close(indent + 1);
            em.push_close(indent);
            return;
        }
    }
    emit_view_list(em, body, ctx, bound, indent);
}

pub(super) fn collect_write_names(
    stmts: &[Stmt],
    collections: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    let empty = BTreeSet::new();
    for s in stmts {
        match s {
            Stmt::Let { name, expr, .. } if is_collection_write(expr, collections, &empty) => {
                out.insert(name.clone());
            }
            Stmt::If {
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                collect_write_names(then_body, collections, out);
                for (_, b) in elif_branches {
                    collect_write_names(b, collections, out);
                }
                collect_write_names(else_body, collections, out);
            }
            Stmt::IfLet {
                then_body,
                else_body,
                ..
            } => {
                collect_write_names(then_body, collections, out);
                collect_write_names(else_body, collections, out);
            }
            Stmt::Match { arms, .. } => {
                for (_, b) in arms {
                    collect_write_names(b, collections, out);
                }
            }
            _ => {}
        }
    }
}

fn is_collection_write(
    expr: &Expr,
    collections: &BTreeSet<String>,
    bound: &BTreeSet<String>,
) -> bool {
    if let Expr::Call { callee, .. } = expr {
        if let Expr::Field { base, field, .. } = callee.as_ref() {
            if let Expr::Ident(cname, _) = base.as_ref() {
                return !bound.contains(cname)
                    && collections.contains(cname)
                    && matches!(field.as_str(), "add" | "put" | "set" | "remove" | "delete");
            }
        }
    }
    false
}

pub(super) fn emit_view_list(
    em: &mut Emitter<'_>,
    nodes: &[ViewNode],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    indent: usize,
) {
    let mut local_bound = bound.clone();
    for node in nodes {
        emit_view_node(em, node, ctx, &local_bound, indent);
        if let ViewNode::Let { name, .. } = node {
            local_bound.insert(name.clone());
        }
    }
}

pub(super) fn emit_view_node(
    em: &mut Emitter<'_>,
    node: &ViewNode,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    indent: usize,
) {
    match node {
        ViewNode::Hole(span) => em.push_line(em.line_of(span.start), indent, "?"),
        ViewNode::Let { name, expr, span } => {
            let mut buf = em.new_buf(indent);
            buf.push_str(&format!("let {name} = "));
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            em.push_buf(em.line_of(span.start), indent, buf);
        }
        ViewNode::Element {
            tag,
            anchor,
            attrs,
            inline_content,
            children,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_origin(
                tag,
                contract_slate::hir_api::Span {
                    module: span.module,
                    start: span.start,
                    end: span.start.saturating_add(tag.len() as u32),
                },
            );
            let has_args = inline_content.is_some() || anchor.is_some() || !attrs.is_empty();
            if has_args {
                buf.push_char('(');
                let mut first = true;
                if let Some(content) = inline_content {
                    emit_expr_into(&mut buf, content, ctx, bound, false);
                    first = false;
                }
                if let Some(id) = anchor {
                    if !first {
                        buf.push_str(", ");
                    }
                    buf.push_str(&format!("id=\"{}\"", escape_str(id)));
                    first = false;
                }
                for a in attrs {
                    if !first {
                        buf.push_str(", ");
                    }
                    let is_style = contract_slate::props_table::is_style_prop(&a.name);
                    buf.push_origin(
                        &a.name,
                        contract_slate::hir_api::Span {
                            module: a.span.module,
                            start: a.span.start,
                            end: a.span.start.saturating_add(a.name.len() as u32),
                        },
                    );
                    buf.push_char('=');
                    emit_expr_into(&mut buf, &a.value, ctx, bound, is_style);
                    first = false;
                }
                buf.push_end_paren(ln);
            }
            if children.is_empty() {
                em.push_buf(ln, indent, buf);
            } else {
                buf.push_str(" {");
                em.push_buf(ln, indent, buf);
                emit_view_list(em, children, ctx, bound, indent + 1);
                em.push_close(indent);
            }
        }
        ViewNode::ComponentUse {
            name,
            anchor,
            attrs,
            children,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_origin(
                name,
                contract_slate::hir_api::Span {
                    module: span.module,
                    start: span.start,
                    end: span.start.saturating_add(name.len() as u32),
                },
            );
            buf.push_char('(');
            let mut first = true;
            if let Some(id) = anchor {
                buf.push_str(&format!("id=\"{}\"", escape_str(id)));
                first = false;
            }
            for a in attrs {
                if !first {
                    buf.push_str(", ");
                }
                buf.push_origin(
                    &a.name,
                    contract_slate::hir_api::Span {
                        module: a.span.module,
                        start: a.span.start,
                        end: a.span.start.saturating_add(a.name.len() as u32),
                    },
                );
                buf.push_char('=');
                emit_expr_into(&mut buf, &a.value, ctx, bound, false);
                first = false;
            }
            buf.push_end_paren(ln);
            if children.is_empty() {
                em.push_buf(ln, indent, buf);
            } else {
                buf.push_str(" {");
                em.push_buf(ln, indent, buf);
                emit_view_list(em, children, ctx, bound, indent + 1);
                em.push_close(indent);
            }
        }
        ViewNode::If {
            cond,
            then_children,
            elif_branches,
            else_children,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_str("if ");
            emit_expr_into(&mut buf, cond, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            emit_view_list(em, then_children, ctx, bound, indent + 1);
            for (ec, eb) in elif_branches {
                let mut ebuf = em.new_buf(indent);
                ebuf.push_str("} else if ");
                emit_expr_into(&mut ebuf, ec, ctx, bound, false);
                ebuf.push_str(" {");
                em.push_buf(em.line_of(ec.span().start), indent, ebuf);
                emit_view_list(em, eb, ctx, bound, indent + 1);
            }
            if !else_children.is_empty() {
                em.push_cont(indent, "} else {");
                emit_view_list(em, else_children, ctx, bound, indent + 1);
            }
            em.push_close(indent);
        }
        ViewNode::IfLet {
            name,
            expr,
            then_children,
            else_children,
            span,
        } => {
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_str("match ");
            emit_expr_into(&mut buf, expr, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            em.push_cont(indent + 1, &format!("case some({name}) {{"));
            let mut inner = bound.clone();
            inner.insert(name.clone());
            emit_view_list(em, then_children, ctx, &inner, indent + 2);
            em.push_close(indent + 1);
            em.push_cont(indent + 1, "case none {");
            emit_view_list(em, else_children, ctx, bound, indent + 2);
            em.push_close(indent + 1);
            em.push_close(indent);
        }
        ViewNode::Match {
            subject,
            arms,
            span,
        } => {
            let ln = em.line_of(span.start);
            if let Some(handle) = match_handle_kind(subject, ctx, bound) {
                emit_handle_match_view(em, handle, arms, ctx, bound, ln, indent);
                return;
            }
            let mut buf = em.new_buf(indent);
            buf.push_str("match ");
            emit_expr_into(&mut buf, subject, ctx, bound, false);
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            for (pat, body) in arms {
                em.push_cont(indent + 1, &format!("case {} {{", emit_pattern(pat)));
                let mut inner = bound.clone();
                collect_pattern_binders(pat, &mut inner);
                emit_view_list(em, body, ctx, &inner, indent + 2);
                em.push_close(indent + 1);
            }
            em.push_close(indent);
        }
        ViewNode::For {
            item,
            index,
            list,
            key,
            body,
            empty,
            span,
        } => {
            let ln = em.line_of(span.start);
            let binder = match index {
                Some(idx) => format!("{item}, {idx}"),
                None => item.clone(),
            };
            let mut inner = bound.clone();
            inner.insert(item.clone());
            if let Some(idx) = index {
                inner.insert(idx.clone());
            }
            let mut buf = em.new_buf(indent);
            buf.push_str(&format!("for {binder} in "));
            emit_expr_into(&mut buf, list, ctx, bound, false);
            if let Some(k) = key {
                buf.push_str(" key=");
                emit_expr_into(&mut buf, k, ctx, &inner, false);
            }
            buf.push_str(" {");
            em.push_buf(ln, indent, buf);
            emit_view_list(em, body, ctx, &inner, indent + 1);
            em.push_close(indent);
            if !empty.is_empty() {
                em.push_cont(indent, "empty {");
                emit_view_list(em, empty, ctx, bound, indent + 1);
                em.push_close(indent);
            }
        }
        ViewNode::SlotOutlet {
            name,
            fallback,
            span,
            ..
        } => {
            let ln = em.line_of(span.start);
            if name.is_none() && fallback.is_empty() {
                em.push_line(ln, indent, "children");
                return;
            }
            let head = match name {
                Some(n) => format!("slot {n}"),
                None => "slot".into(),
            };
            if fallback.is_empty() {
                em.push_line(ln, indent, &head);
            } else {
                em.push_line(ln, indent, &format!("{head} {{"));
                emit_view_list(em, fallback, ctx, bound, indent + 1);
                em.push_close(indent);
            }
        }
        ViewNode::SlotFill {
            name,
            binders,
            inline_expr,
            body,
            span,
            ..
        } => {
            let ln = em.line_of(span.start);
            let slot_name = name.as_deref().unwrap_or("default");
            let mut inner = bound.clone();
            for b in binders {
                inner.insert(b.clone());
            }
            em.push_line(ln, indent, &format!("@{slot_name} {{"));
            if let Some(e) = inline_expr {
                let mut buf = em.new_buf(indent + 1);
                buf.push_str("text(");
                emit_expr_into(&mut buf, e, ctx, &inner, false);
                buf.push_end_paren(ln);
                em.push_buf(ln, indent + 1, buf);
            }
            emit_view_list(em, body, ctx, &inner, indent + 1);
            em.push_close(indent);
        }
        ViewNode::Chrome { name, body, span } => {
            let ln = em.line_of(span.start);
            em.push_line(ln, indent, &format!("chrome {name} {{"));
            emit_view_list(em, body, ctx, bound, indent + 1);
            em.push_close(indent);
        }
        ViewNode::WithStyle { attrs, body, span } => {
            // Emit real `with style(...)` (`Node::WithStyle`, zero wrapper nodes, `LLP 1229.005` D4.2).
            let ln = em.line_of(span.start);
            let mut buf = em.new_buf(indent);
            buf.push_str("with style(");
            for (i, a) in attrs.iter().enumerate() {
                if i > 0 {
                    buf.push_str(", ");
                }
                buf.push_origin(
                    &a.name,
                    contract_slate::hir_api::Span {
                        module: a.span.module,
                        start: a.span.start,
                        end: a.span.start.saturating_add(a.name.len() as u32),
                    },
                );
                buf.push_char('=');
                emit_expr_into(&mut buf, &a.value, ctx, bound, true);
            }
            buf.push_str(") {");
            em.push_buf(ln, indent, buf);
            emit_view_list(em, body, ctx, bound, indent + 1);
            em.push_close(indent);
        }
    }
}
