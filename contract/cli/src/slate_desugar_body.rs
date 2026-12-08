//! Statement, view, type, and expression desugaring for Contract Slate v1.
use super::*;

pub(super) fn emit_stmt(em: &mut Emitter<'_>, stmt: &Stmt, ctx: &CompCtx, indent: usize) {
    match stmt {
        Stmt::Let {
            name, expr, span, ..
        } => {
            let ln = em.line_of(span.start);
            let kw = if is_collection_write(expr, &ctx.collections) {
                "write"
            } else {
                "let"
            };
            em.push_line(
                ln,
                indent,
                &format!("{kw} {name} = {}", emit_expr(expr, ctx, false)),
            );
        }
        Stmt::Assign { target, expr, span } => {
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("{target} = {}", emit_expr(expr, ctx, false)),
            );
        }
        Stmt::If {
            cond,
            then_body,
            elif_branches,
            else_body,
            span,
        } => {
            let ln = em.line_of(span.start);
            em.push_line(
                ln,
                indent,
                &format!("if {} {{", emit_expr(cond, ctx, false)),
            );
            for s in then_body {
                emit_stmt(em, s, ctx, indent + 1);
            }
            for (ec, eb) in elif_branches {
                em.push_line(
                    em.line_of(ec.span().start),
                    indent,
                    &format!("}} else if {} {{", emit_expr(ec, ctx, false)),
                );
                for s in eb {
                    emit_stmt(em, s, ctx, indent + 1);
                }
            }
            if !else_body.is_empty() {
                em.push_line(ln, indent, "} else {");
                for s in else_body {
                    emit_stmt(em, s, ctx, indent + 1);
                }
            }
            em.push_line(ln, indent, "}");
        }
        Stmt::IfLet {
            name,
            expr,
            then_body,
            else_body,
            span,
        } => {
            let ln = em.line_of(span.start);
            em.push_line(
                ln,
                indent,
                &format!("match {} {{", emit_expr(expr, ctx, false)),
            );
            em.push_line(ln, indent + 1, &format!("case some({name}) {{"));
            for s in then_body {
                emit_stmt(em, s, ctx, indent + 2);
            }
            em.push_line(ln, indent + 1, "}");
            em.push_line(ln, indent + 1, "case none {");
            for s in else_body {
                emit_stmt(em, s, ctx, indent + 2);
            }
            em.push_line(ln, indent + 1, "}");
            em.push_line(ln, indent, "}");
        }
        Stmt::Match {
            subject,
            arms,
            span,
        } => {
            let ln = em.line_of(span.start);
            em.push_line(
                ln,
                indent,
                &format!("match {} {{", emit_expr(subject, ctx, false)),
            );
            for (pat, body) in arms {
                em.push_line(ln, indent + 1, &format!("case {} {{", emit_pattern(pat)));
                for s in body {
                    emit_stmt(em, s, ctx, indent + 2);
                }
                em.push_line(ln, indent + 1, "}");
            }
            em.push_line(ln, indent, "}");
        }
        Stmt::Send {
            slot,
            source,
            args,
            span,
        } => {
            let ln = em.line_of(span.start);
            if let Some(src_name) = source {
                let a_str: Vec<String> = args.iter().map(|a| emit_expr(a, ctx, false)).collect();
                em.push_line(
                    ln,
                    indent,
                    &format!("send {slot} = {src_name}({})", a_str.join(", ")),
                );
            } else if let Some(sd) = ctx.sends.get(slot) {
                let mut subst = BTreeMap::new();
                for ((pname, _), arg) in sd.params.iter().zip(args.iter()) {
                    subst.insert(pname.clone(), emit_expr(arg, ctx, false));
                }
                let call_args: Vec<String> = if sd.args.is_empty() && !args.is_empty() {
                    args.iter().map(|a| emit_expr(a, ctx, false)).collect()
                } else {
                    sd.args
                        .iter()
                        .map(|a| emit_expr_with_subst(a, ctx, false, &subst))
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
            let a_str: Vec<String> = args.iter().map(|a| emit_expr(a, ctx, false)).collect();
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("{event}({})", a_str.join(", ")),
            );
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
                    Expr::NamedArg { value, .. } => path_args.push(emit_expr(value, ctx, false)),
                    other => path_args.push(emit_expr(other, ctx, false)),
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
        Stmt::Return { .. } | Stmt::Abort { .. } => {}
        Stmt::Expr { expr, span } => {
            let ln = em.line_of(span.start);
            let s = emit_expr(expr, ctx, false);
            if is_collection_write(expr, &ctx.collections) {
                em.push_line(ln, indent, &format!("write _ = {s}"));
            } else {
                em.push_line(ln, indent, &s);
            }
        }
    }
}

pub(super) fn collect_write_names(
    stmts: &[Stmt],
    collections: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    for s in stmts {
        match s {
            Stmt::Let { name, expr, .. } if is_collection_write(expr, collections) => {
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

fn is_collection_write(expr: &Expr, collections: &BTreeSet<String>) -> bool {
    if let Expr::Call { callee, .. } = expr {
        if let Expr::Field { base, field, .. } = callee.as_ref() {
            if let Expr::Ident(cname, _) = base.as_ref() {
                return collections.contains(cname)
                    && matches!(field.as_str(), "add" | "put" | "set" | "remove" | "delete");
            }
        }
    }
    false
}

pub(super) fn emit_view_node(em: &mut Emitter<'_>, node: &ViewNode, ctx: &CompCtx, indent: usize) {
    match node {
        ViewNode::Hole(span) => em.push_line(em.line_of(span.start), indent, "?"),
        ViewNode::Let { name, expr, span } => {
            em.push_line(
                em.line_of(span.start),
                indent,
                &format!("let {name} = {}", emit_expr(expr, ctx, false)),
            );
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
            let mut arg_parts = Vec::new();
            if let Some(content) = inline_content {
                arg_parts.push(emit_expr(content, ctx, false));
            }
            if let Some(id) = anchor {
                arg_parts.push(format!("id=\"{}\"", escape_str(id)));
            }
            for a in attrs {
                let is_style = contract_slate::props_table::is_style_prop(&a.name);
                arg_parts.push(format!("{}={}", a.name, emit_expr(&a.value, ctx, is_style)));
            }
            let head = if arg_parts.is_empty() {
                tag.clone()
            } else {
                format!("{tag}({})", arg_parts.join(", "))
            };
            if children.is_empty() {
                em.push_line(ln, indent, &head);
            } else {
                em.push_line(ln, indent, &format!("{head} {{"));
                for ch in children {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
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
            let mut arg_parts = Vec::new();
            if let Some(id) = anchor {
                arg_parts.push(format!("id=\"{}\"", escape_str(id)));
            }
            for a in attrs {
                arg_parts.push(format!("{}={}", a.name, emit_expr(&a.value, ctx, false)));
            }
            let head = format!("{name}({})", arg_parts.join(", "));
            if children.is_empty() {
                em.push_line(ln, indent, &head);
            } else {
                em.push_line(ln, indent, &format!("{head} {{"));
                for ch in children {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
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
            em.push_line(
                ln,
                indent,
                &format!("if {} {{", emit_expr(cond, ctx, false)),
            );
            for ch in then_children {
                emit_view_node(em, ch, ctx, indent + 1);
            }
            for (ec, eb) in elif_branches {
                em.push_line(
                    em.line_of(ec.span().start),
                    indent,
                    &format!("}} else if {} {{", emit_expr(ec, ctx, false)),
                );
                for ch in eb {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
            }
            if !else_children.is_empty() {
                em.push_line(ln, indent, "} else {");
                for ch in else_children {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
            }
            em.push_line(ln, indent, "}");
        }
        ViewNode::IfLet {
            name,
            expr,
            then_children,
            else_children,
            span,
        } => {
            let ln = em.line_of(span.start);
            em.push_line(
                ln,
                indent,
                &format!("match {} {{", emit_expr(expr, ctx, false)),
            );
            em.push_line(ln, indent + 1, &format!("case some({name}) {{"));
            for ch in then_children {
                emit_view_node(em, ch, ctx, indent + 2);
            }
            em.push_line(ln, indent + 1, "}");
            em.push_line(ln, indent + 1, "case none {");
            for ch in else_children {
                emit_view_node(em, ch, ctx, indent + 2);
            }
            em.push_line(ln, indent + 1, "}");
            em.push_line(ln, indent, "}");
        }
        ViewNode::Match {
            subject,
            arms,
            span,
        } => {
            let ln = em.line_of(span.start);
            em.push_line(
                ln,
                indent,
                &format!("match {} {{", emit_expr(subject, ctx, false)),
            );
            for (pat, body) in arms {
                em.push_line(ln, indent + 1, &format!("case {} {{", emit_pattern(pat)));
                for ch in body {
                    emit_view_node(em, ch, ctx, indent + 2);
                }
                em.push_line(ln, indent + 1, "}");
            }
            em.push_line(ln, indent, "}");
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
            let key_part = match key {
                Some(k) => format!(" key={}", emit_expr(k, ctx, false)),
                None => String::new(),
            };
            em.push_line(
                ln,
                indent,
                &format!(
                    "for {binder} in {}{key_part} {{",
                    emit_expr(list, ctx, false)
                ),
            );
            for ch in body {
                emit_view_node(em, ch, ctx, indent + 1);
            }
            em.push_line(ln, indent, "}");
            if !empty.is_empty() {
                em.push_line(ln, indent, "empty {");
                for ch in empty {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
                em.push_line(ln, indent, "}");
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
                for ch in fallback {
                    emit_view_node(em, ch, ctx, indent + 1);
                }
                em.push_line(ln, indent, "}");
            }
        }
        ViewNode::SlotFill {
            name,
            inline_expr,
            body,
            span,
            ..
        } => {
            let ln = em.line_of(span.start);
            let slot_name = name.as_deref().unwrap_or("default");
            em.push_line(ln, indent, &format!("@{slot_name} {{"));
            if let Some(e) = inline_expr {
                em.push_line(
                    ln,
                    indent + 1,
                    &format!("text({})", emit_expr(e, ctx, false)),
                );
            }
            for ch in body {
                emit_view_node(em, ch, ctx, indent + 1);
            }
            em.push_line(ln, indent, "}");
        }
        ViewNode::Chrome { name, body, span } => {
            let ln = em.line_of(span.start);
            em.push_line(ln, indent, &format!("chrome {name} {{"));
            for ch in body {
                emit_view_node(em, ch, ctx, indent + 1);
            }
            em.push_line(ln, indent, "}");
        }
        ViewNode::WithStyle { attrs, body, span } => {
            let ln = em.line_of(span.start);
            let parts: Vec<String> = attrs
                .iter()
                .map(|a| format!("{}={}", a.name, emit_expr(&a.value, ctx, true)))
                .collect();
            em.push_line(ln, indent, &format!("view({}) {{", parts.join(", ")));
            for ch in body {
                emit_view_node(em, ch, ctx, indent + 1);
            }
            em.push_line(ln, indent, "}");
        }
    }
}

pub(super) fn emit_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Name(n) => match n.as_str() {
            "int" | "float" => "number".into(),
            "Color" => "string".into(),
            other => other.to_string(),
        },
        TypeExpr::Option(inner) => format!("option<{}>", emit_type(inner)),
        TypeExpr::List(inner) => format!("{}[]", emit_type(inner)),
        TypeExpr::BoundedList(inner, n) => format!("{}[{n}]", emit_type(inner)),
        TypeExpr::Id(brand) => format!("Id<{brand}, string>"),
        TypeExpr::IdCarrier(brand, carrier) => {
            let c = if carrier == "int" {
                "number"
            } else {
                carrier.as_str()
            };
            format!("Id<{brand}, {c}>")
        }
        TypeExpr::Event(params) => {
            if params.is_empty() {
                "action()".into()
            } else {
                let ps: Vec<String> = params.iter().map(emit_type).collect();
                format!("action({})", ps.join(", "))
            }
        }
        TypeExpr::Sum(variants) => {
            let lits: Vec<String> = variants
                .iter()
                .filter_map(|v| match v {
                    SumVariant::StringLit(s) => Some(format!("\"{}\"", escape_str(s))),
                    _ => None,
                })
                .collect();
            format!("enum<{}>", lits.join(", "))
        }
        TypeExpr::Refined(inner, pred) => {
            let p = match pred {
                RefinementPred::Range(lo, hi) => format!("{lo}..{hi}"),
                RefinementPred::NotEmpty => "!isEmpty".into(),
                RefinementPred::MaxLength(n) => format!("length <= {n}"),
            };
            format!("{} where {p}", emit_type(inner))
        }
        TypeExpr::Record(fields) => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", emit_type(v)))
                .collect();
            format!("{{ {} }}", fs.join(", "))
        }
    }
}

pub(super) fn emit_pattern(pat: &MatchPattern) -> String {
    match pat {
        MatchPattern::Wildcard(_) => "_".into(),
        MatchPattern::Str(s, _) => format!("\"{}\"", escape_str(s)),
        MatchPattern::StrOr(lits, _) => lits
            .iter()
            .map(|s| format!("\"{}\"", escape_str(s)))
            .collect::<Vec<_>>()
            .join(" | "),
        MatchPattern::Int(n, _) => n.to_string(),
        MatchPattern::Bool(b, _) => b.to_string(),
        MatchPattern::Null(_) => "none".into(),
        MatchPattern::Ident(s, _) => s.clone(),
        MatchPattern::Outcome { tag, binders, .. } => {
            let mapped = match tag.as_str() {
                "ok" => "Ok",
                "err" => "Failed",
                "pending" => "Pending",
                "idle" => "Idle",
                other => other,
            };
            if binders.is_empty() {
                mapped.to_string()
            } else {
                format!("{mapped}({})", binders.join(", "))
            }
        }
        MatchPattern::Variant {
            qualifier,
            name,
            args,
            ..
        } => {
            let head = match qualifier {
                Some(q) => format!("{q}.{name}"),
                None => name.clone(),
            };
            if args.is_empty() {
                head
            } else {
                let ps: Vec<String> = args.iter().map(emit_pattern).collect();
                format!("{head}({})", ps.join(", "))
            }
        }
    }
}

pub(super) fn emit_expr_plain(expr: &Expr, style_val: bool) -> String {
    emit_expr_plain_subst(expr, style_val, &BTreeMap::new())
}

pub(super) fn emit_expr_plain_subst(
    expr: &Expr,
    style_val: bool,
    subst: &BTreeMap<String, String>,
) -> String {
    let empty = CompCtx {
        loads: BTreeSet::new(),
        sends: BTreeMap::new(),
        nav_name: None,
        collections: BTreeSet::new(),
        writes: BTreeSet::new(),
    };
    emit_expr_with_subst(expr, &empty, style_val, subst)
}

pub(super) fn emit_expr(expr: &Expr, ctx: &CompCtx, style_val: bool) -> String {
    emit_expr_with_subst(expr, ctx, style_val, &BTreeMap::new())
}

fn emit_expr_with_subst(
    expr: &Expr,
    ctx: &CompCtx,
    style_val: bool,
    subst: &BTreeMap<String, String>,
) -> String {
    match expr {
        Expr::Int(n, _) => n.to_string(),
        Expr::Float(f, _) => {
            let s = f.to_string();
            s
        }
        Expr::UnitLit(u, _) => format!("\"{}\"", escape_str(u)),
        Expr::Bool(b, _) => b.to_string(),
        Expr::Null(_) => "none".into(),
        Expr::Hole(_) => "?".into(),
        Expr::Str(s, _) => format!("\"{}\"", escape_str(s)),
        Expr::HexColor(h, _) => format!("\"{}\"", escape_str(h)),
        Expr::Anchor(a, _) => format!("\"{}\"", escape_str(a)),
        Expr::Interpolated(parts, _) => {
            let mut out = String::from("`");
            for p in parts {
                match p {
                    Expr::Str(s, _) => {
                        out.push_str(
                            &s.replace('\\', "\\\\")
                                .replace('`', "\\`")
                                .replace("${", "\\${"),
                        );
                    }
                    other => {
                        out.push_str("${");
                        out.push_str(&emit_expr_with_subst(other, ctx, false, subst));
                        out.push('}');
                    }
                }
            }
            out.push('`');
            out
        }
        Expr::Ident(n, _) => {
            if let Some(rep) = subst.get(n) {
                return rep.clone();
            }
            if n == "none" {
                return "none".into();
            }
            n.clone()
        }
        Expr::Unary { op, expr, .. } => {
            let inner = emit_expr_with_subst(expr, ctx, false, subst);
            match op {
                UnOp::Neg => format!("(-{inner})"),
                UnOp::Not => format!("(!{inner})"),
            }
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            let l = emit_expr_with_subst(left, ctx, false, subst);
            let r = emit_expr_with_subst(right, ctx, false, subst);
            let sym = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Rem => "%",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::And => "&&",
                BinOp::Or => "||",
            };
            format!("({l} {sym} {r})")
        }
        Expr::Coalesce { left, right, .. } => {
            let l = emit_expr_with_subst(left, ctx, false, subst);
            let r = emit_expr_with_subst(right, ctx, false, subst);
            format!("({l} ?? {r})")
        }
        Expr::Ternary { cond, yes, no, .. } => {
            let c = emit_expr_with_subst(cond, ctx, false, subst);
            let y = emit_expr_with_subst(yes, ctx, style_val, subst);
            let n = emit_expr_with_subst(no, ctx, style_val, subst);
            format!("({c} ? {y} : {n})")
        }
        Expr::Field {
            base,
            field,
            optional,
            ..
        } => {
            if !optional {
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if ctx.nav_name.as_deref() == Some(bname.as_str()) && field == "current" {
                        return format!("top({bname})");
                    }
                    if ctx.loads.contains(bname) {
                        return match field.as_str() {
                            "ok" => format!("({bname} is Ok)"),
                            "settled" => format!("(!pending({bname}))"),
                            "current" => format!("current({bname})"),
                            "pending" => format!("pending({bname})"),
                            "failed" => format!("failed({bname})"),
                            "err" => format!("failure({bname})"),
                            "value" => bname.clone(),
                            _ => format!("{bname}.{field}"),
                        };
                    }
                    if ctx.sends.contains_key(bname) {
                        return match field.as_str() {
                            "ok" => format!("({bname} is Ok)"),
                            "settled" => format!("(!pending({bname}))"),
                            "pending" => format!("pending({bname})"),
                            "failed" => format!("failed({bname})"),
                            "err" => format!("failure({bname})"),
                            "value" => bname.clone(),
                            _ => format!("{bname}.{field}"),
                        };
                    }
                    if ctx.collections.contains(bname) {
                        return match field.as_str() {
                            "current" => format!("current({bname})"),
                            "pending" => format!("pending({bname})"),
                            "failed" => format!("failed({bname})"),
                            "err" => format!("failure({bname})"),
                            _ => format!("{bname}.{field}"),
                        };
                    }
                    if ctx.writes.contains(bname) {
                        return match field.as_str() {
                            "pending" => format!("pending({bname})"),
                            "failed" => format!("failed({bname})"),
                            "err" => format!("failure({bname})"),
                            _ => format!("{bname}.{field}"),
                        };
                    }
                }
                match field.as_str() {
                    "scalars" => {
                        return format!(
                            "scalars({})",
                            emit_expr_with_subst(base, ctx, false, subst)
                        );
                    }
                    "utf16Length" => {
                        return format!(
                            "utf16Length({})",
                            emit_expr_with_subst(base, ctx, false, subst)
                        );
                    }
                    "utf8Bytes" => {
                        return format!(
                            "utf8Bytes({})",
                            emit_expr_with_subst(base, ctx, false, subst)
                        );
                    }
                    _ => {}
                }
            }
            let b = emit_expr_with_subst(base, ctx, false, subst);
            if *optional {
                format!("{b}?.{field}")
            } else {
                format!("{b}.{field}")
            }
        }
        Expr::Index { base, index, .. } => {
            let b = emit_expr_with_subst(base, ctx, false, subst);
            let i = emit_expr_with_subst(index, ctx, false, subst);
            format!("at({b}, {i})")
        }
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident(cname, _) = callee.as_ref() {
                if cname == "IntToFloat" && args.len() == 1 {
                    return format!("({})", emit_expr_with_subst(&args[0], ctx, false, subst));
                }
                if cname == "Color" && args.len() == 1 {
                    return emit_expr_with_subst(&args[0], ctx, true, subst);
                }
                if let Some(rest) = cname.strip_prefix("parseId<") {
                    let inner = rest.trim_end_matches('>');
                    let mut sp = inner.split(',');
                    let brand = sp.next().unwrap_or("");
                    let carrier = match sp.next().unwrap_or("string") {
                        "int" => "number",
                        other => other,
                    };
                    let a: Vec<String> = args
                        .iter()
                        .map(|x| emit_expr_with_subst(x, ctx, false, subst))
                        .collect();
                    return format!("parseId<{brand}, {carrier}>({})", a.join(", "));
                }
            }
            let c = emit_expr_with_subst(callee, ctx, false, subst);
            let a: Vec<String> = args
                .iter()
                .map(|x| emit_expr_with_subst(x, ctx, false, subst))
                .collect();
            format!("{c}({})", a.join(", "))
        }
        Expr::NamedArg { name, value, .. } => {
            format!("{name}={}", emit_expr_with_subst(value, ctx, false, subst))
        }
        Expr::With { base, fields, .. } => {
            let b = emit_expr_with_subst(base, ctx, false, subst);
            let fs: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}={}", emit_expr_with_subst(v, ctx, false, subst)))
                .collect();
            format!("with({b}, {})", fs.join(", "))
        }
        Expr::Match { subject, arms, .. } => {
            let s = emit_expr_with_subst(subject, ctx, false, subst);
            let ps: Vec<String> = arms
                .iter()
                .map(|(p, e)| {
                    format!(
                        "case {} => {}",
                        emit_pattern(p),
                        emit_expr_with_subst(e, ctx, style_val, subst)
                    )
                })
                .collect();
            format!("match {s} {{ {} }}", ps.join(", "))
        }
        Expr::Lambda { params, body, .. } => {
            let b = if subst.is_empty() {
                emit_expr_with_subst(body, ctx, false, subst)
            } else {
                let mut inner = subst.clone();
                for p in params {
                    inner.remove(p);
                }
                emit_expr_with_subst(body, ctx, false, &inner)
            };
            if params.len() == 1 {
                format!("{} => {b}", params[0])
            } else {
                format!("({}) => {b}", params.join(", "))
            }
        }
        Expr::Record { fields, .. } => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", emit_expr_with_subst(v, ctx, false, subst)))
                .collect();
            format!("{{ {} }}", fs.join(", "))
        }
        Expr::List { items, .. } => {
            let is_: Vec<String> = items
                .iter()
                .map(|x| emit_expr_with_subst(x, ctx, false, subst))
                .collect();
            format!("[{}]", is_.join(", "))
        }
    }
}

pub(super) fn emit_raw_block_preview(
    em: &mut Emitter<'_>,
    orig_src: &str,
    raw_span: contract_slate::hir_api::Span,
) {
    let start = (raw_span.start as usize).min(orig_src.len());
    let end = (raw_span.end as usize).min(orig_src.len()).max(start);
    let base_line = em.line_of(raw_span.start);
    for (idx, line) in orig_src[start..end].lines().enumerate() {
        let trimmed = line.trim_end();
        let rewritten = if trimmed.ends_with(':') {
            trimmed.strip_suffix(':').unwrap_or(trimmed).to_string()
        } else {
            trimmed.to_string()
        };
        if !rewritten.trim().is_empty() {
            em.push_line(base_line + idx as u32, 0, &rewritten);
        }
    }
}

pub(super) fn emit_raw_test_or_prop(
    em: &mut Emitter<'_>,
    orig_src: &str,
    raw_span: contract_slate::hir_api::Span,
) {
    let start = (raw_span.start as usize).min(orig_src.len());
    let end = (raw_span.end as usize).min(orig_src.len()).max(start);
    let base_line = em.line_of(raw_span.start);
    for (idx, line) in orig_src[start..end].lines().enumerate() {
        let trimmed = line.trim_end();
        let rewritten = if idx == 0 && trimmed.ends_with(':') {
            trimmed.strip_suffix(':').unwrap_or(trimmed)
        } else {
            trimmed
        };
        if !rewritten.trim().is_empty() {
            em.push_line(base_line + idx as u32, 0, rewritten);
        }
    }
}

pub(super) fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}
