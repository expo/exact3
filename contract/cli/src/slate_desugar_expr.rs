//! Type, pattern, expression, and raw-block desugaring for Contract Slate v1.

use super::*;

pub(super) fn emit_type(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Name(n) => match n.as_str() {
            "int" => "int".into(),
            "float" => "float".into(),
            "Color" => "string".into(),
            other => other.to_string(),
        },
        TypeExpr::Option(inner) => format!("option<{}>", emit_type(inner)),
        TypeExpr::List(inner) => format!("{}[]", emit_type(inner)),
        TypeExpr::BoundedList(inner, n) => format!("{}[{n}]", emit_type(inner)),
        TypeExpr::Id(brand) => format!("Id<{brand}, string>"),
        TypeExpr::IdCarrier(brand, carrier) => format!("Id<{brand}, {carrier}>"),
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

fn empty_ctx() -> CompCtx {
    CompCtx {
        loads: BTreeMap::new(),
        sends: BTreeMap::new(),
        nav_name: None,
        collections: BTreeSet::new(),
        writes: BTreeSet::new(),
    }
}

pub(super) fn emit_expr_plain_into(buf: &mut LineBuf<'_>, expr: &Expr, style_val: bool) {
    let ctx = empty_ctx();
    let bound = BTreeSet::new();
    let subst = BTreeMap::new();
    emit_expr_buf(buf, expr, &ctx, &bound, style_val, &subst);
}

pub(super) fn emit_expr_plain_subst(
    expr: &Expr,
    style_val: bool,
    subst: &BTreeMap<String, String>,
) -> String {
    let ctx = empty_ctx();
    let bound = BTreeSet::new();
    emit_expr_with_subst(expr, &ctx, &bound, style_val, subst)
}

pub(super) fn emit_expr(
    expr: &Expr,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    style_val: bool,
) -> String {
    emit_expr_with_subst(expr, ctx, bound, style_val, &BTreeMap::new())
}

pub(super) fn emit_expr_into(
    buf: &mut LineBuf<'_>,
    expr: &Expr,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    style_val: bool,
) {
    emit_expr_buf(buf, expr, ctx, bound, style_val, &BTreeMap::new());
}

pub(super) fn emit_expr_with_subst(
    expr: &Expr,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    style_val: bool,
    subst: &BTreeMap<String, String>,
) -> String {
    let idx = LineIndex::new("");
    let mut buf = LineBuf::new(0, &idx, "");
    emit_expr_buf(&mut buf, expr, ctx, bound, style_val, subst);
    buf.text
}

fn emit_expr_buf(
    buf: &mut LineBuf<'_>,
    expr: &Expr,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    style_val: bool,
    subst: &BTreeMap<String, String>,
) {
    match expr {
        Expr::Int(n, sp) => {
            if style_val {
                buf.push_origin(&n.to_string(), *sp);
            } else {
                buf.push_origin(&format!("__i53({n})"), *sp);
            }
        }
        Expr::Float(f, sp) => {
            if style_val {
                buf.push_origin(&f.to_string(), *sp);
            } else {
                buf.push_origin(&format!("__f64({f})"), *sp);
            }
        }
        Expr::UnitLit(u, sp) => buf.push_origin(&format!("\"{}\"", escape_str(u)), *sp),
        Expr::Bool(b, sp) => buf.push_origin(&b.to_string(), *sp),
        Expr::Null(sp) => buf.push_origin("none", *sp),
        Expr::Hole(sp) => buf.push_origin("?", *sp),
        Expr::Str(s, sp) => buf.push_origin(&format!("\"{}\"", escape_str(s)), *sp),
        Expr::HexColor(h, sp) => buf.push_origin(&format!("\"{}\"", escape_str(h)), *sp),
        Expr::Anchor(a, sp) => buf.push_origin(&format!("\"{}\"", escape_str(a)), *sp),
        Expr::Interpolated(parts, sp) => {
            buf.wrap_origin(*sp, |buf| {
                buf.push_char('`');
                for p in parts {
                    match p {
                        Expr::Str(s, _) => {
                            buf.push_str(
                                &s.replace('\\', "\\\\")
                                    .replace('`', "\\`")
                                    .replace("${", "\\${"),
                            );
                        }
                        other => {
                            buf.push_str("${");
                            emit_expr_buf(buf, other, ctx, bound, false, subst);
                            buf.push_char('}');
                        }
                    }
                }
                buf.push_char('`');
            });
        }
        Expr::Ident(n, sp) => {
            if let Some(rep) = subst.get(n) {
                buf.push_origin(rep, *sp);
                return;
            }
            if n == "none" {
                buf.push_origin("none", *sp);
                return;
            }
            if !bound.contains(n) {
                if let Some(lm) = ctx.loads.get(n) {
                    if let Some(fb) = &lm.fallback {
                        buf.wrap_origin(*sp, |buf| {
                            buf.push_str(&format!("(__res_current({n}) ?? "));
                            if lm.fallback_is_empty {
                                buf.push_str(&format!("__res_fallback({n})"));
                            } else {
                                emit_expr_buf(buf, fb, ctx, bound, false, subst);
                            }
                            buf.push_char(')');
                        });
                        return;
                    }
                }
            }
            buf.push_origin(n, *sp);
        }
        Expr::Unary { op, expr, span } => {
            buf.wrap_origin(*span, |buf| match op {
                UnOp::Neg => {
                    buf.push_str("(-");
                    emit_expr_buf(buf, expr, ctx, bound, style_val, subst);
                    buf.push_char(')');
                }
                UnOp::Not => {
                    buf.push_str("(!");
                    emit_expr_buf(buf, expr, ctx, bound, false, subst);
                    buf.push_char(')');
                }
            });
        }
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => {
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
            buf.wrap_origin(*span, |buf| {
                buf.push_char('(');
                emit_expr_buf(buf, left, ctx, bound, false, subst);
                buf.push_str(&format!(" {sym} "));
                emit_expr_buf(buf, right, ctx, bound, false, subst);
                buf.push_char(')');
            });
        }
        Expr::Coalesce { left, right, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_char('(');
                emit_expr_buf(buf, left, ctx, bound, false, subst);
                buf.push_str(" ?? ");
                emit_expr_buf(buf, right, ctx, bound, false, subst);
                buf.push_char(')');
            });
        }
        Expr::Ternary {
            cond,
            yes,
            no,
            span,
        } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_char('(');
                emit_expr_buf(buf, cond, ctx, bound, false, subst);
                buf.push_str(" ? ");
                emit_expr_buf(buf, yes, ctx, bound, style_val, subst);
                buf.push_str(" : ");
                emit_expr_buf(buf, no, ctx, bound, style_val, subst);
                buf.push_char(')');
            });
        }
        Expr::Field {
            base,
            field,
            optional,
            span,
        } => {
            if !optional {
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if !bound.contains(bname) {
                        if ctx.nav_name.as_deref() == Some(bname.as_str()) && field == "current" {
                            buf.push_origin(&format!("top({bname})"), *span);
                            return;
                        }
                        if ctx.loads.contains_key(bname) {
                            let rewritten = match field.as_str() {
                                "idle" => Some(format!("__res_phase({bname}, __i53(0))")),
                                "pending" => Some(format!("__res_phase({bname}, __i53(1))")),
                                "refreshing" => Some(format!("__res_phase({bname}, __i53(2))")),
                                "fresh" => Some(format!("__res_phase({bname}, __i53(3))")),
                                "failed" => Some(format!("__res_phase({bname}, __i53(4))")),
                                "stale" => Some(format!("__res_phase({bname}, __i53(5))")),
                                "loading" => Some(format!("__res_phase({bname}, __i53(6))")),
                                "faulted" => Some(format!("__res_phase({bname}, __i53(7))")),
                                "current" => Some(format!("__res_current({bname})")),
                                "err" => Some(format!("failure({bname})")),
                                _ => None,
                            };
                            if let Some(r) = rewritten {
                                buf.push_origin(&r, *span);
                                return;
                            }
                        }
                        if ctx.sends.contains_key(bname) {
                            let rewritten = match field.as_str() {
                                "idle" => Some(format!("__mut_phase({bname}, __i53(0))")),
                                "pending" => Some(format!("__mut_phase({bname}, __i53(1))")),
                                "ok" => Some(format!("__mut_phase({bname}, __i53(2))")),
                                "failed" => Some(format!("__mut_phase({bname}, __i53(3))")),
                                "faulted" => Some(format!("__mut_phase({bname}, __i53(4))")),
                                "at_capacity" => Some(format!("__mut_phase({bname}, __i53(5))")),
                                "current" => Some(bname.clone()),
                                "err" => Some(format!("failure({bname})")),
                                _ => None,
                            };
                            if let Some(r) = rewritten {
                                buf.push_origin(&r, *span);
                                return;
                            }
                        }
                        if ctx.collections.contains(bname) {
                            let rewritten = match field.as_str() {
                                "current" => Some(format!("current({bname})")),
                                "pending" => Some(format!("pending({bname})")),
                                "failed" => Some(format!("failed({bname})")),
                                "err" => Some(format!("failure({bname})")),
                                _ => None,
                            };
                            if let Some(r) = rewritten {
                                buf.push_origin(&r, *span);
                                return;
                            }
                        }
                        if ctx.writes.contains(bname) {
                            let rewritten = match field.as_str() {
                                "pending" => Some(format!("pending({bname})")),
                                "failed" => Some(format!("failed({bname})")),
                                "err" => Some(format!("failure({bname})")),
                                _ => None,
                            };
                            if let Some(r) = rewritten {
                                buf.push_origin(&r, *span);
                                return;
                            }
                        }
                    }
                }
                match field.as_str() {
                    "scalars" | "utf16Length" | "utf8Bytes" => {
                        buf.wrap_origin(*span, |buf| {
                            buf.push_str(&format!("{field}("));
                            emit_expr_buf(buf, base, ctx, bound, false, subst);
                            buf.push_char(')');
                        });
                        return;
                    }
                    _ => {}
                }
            }
            buf.wrap_origin(*span, |buf| {
                emit_expr_buf(buf, base, ctx, bound, false, subst);
                if *optional {
                    buf.push_str("?.");
                } else {
                    buf.push_char('.');
                }
                buf.push_str(field);
            });
        }
        Expr::Index { base, index, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_str("at(");
                emit_expr_buf(buf, base, ctx, bound, false, subst);
                buf.push_str(", ");
                emit_expr_buf(buf, index, ctx, bound, false, subst);
                buf.push_char(')');
            });
        }
        Expr::Call { callee, args, span } => {
            // Keyed send predicates `s.pending(k)`, `s.ok(k)`, `s.at_capacity(k)` (`LLP 1229.005` D2.1).
            if let Expr::Field {
                base,
                field,
                optional: false,
                ..
            } = callee.as_ref()
            {
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if !bound.contains(bname) && ctx.sends.contains_key(bname) && args.len() == 1 {
                        let kind = match field.as_str() {
                            "pending" => Some(0),
                            "ok" => Some(1),
                            "at_capacity" => Some(2),
                            _ => None,
                        };
                        if let Some(k) = kind {
                            buf.wrap_origin(*span, |buf| {
                                buf.push_str(&format!("__mut_phase_keyed({bname}, __i53({k}), "));
                                emit_expr_buf(buf, &args[0], ctx, bound, false, subst);
                                buf.push_char(')');
                            });
                            return;
                        }
                    }
                }
            }
            if let Expr::Ident(cname, _) = callee.as_ref() {
                if cname == "light-dark" && args.len() == 2 {
                    emit_light_dark(buf, &args[0], &args[1], *span, ctx, bound, subst);
                    return;
                }
                if cname == "Color" && args.len() == 1 {
                    emit_expr_buf(buf, &args[0], ctx, bound, true, subst);
                    return;
                }
                if let Some(rest) = cname.strip_prefix("parseId<") {
                    let inner = rest.trim_end_matches('>');
                    let mut sp = inner.split(',');
                    let brand = sp.next().unwrap_or("");
                    let carrier = sp.next().unwrap_or("string").trim();
                    buf.wrap_origin(*span, |buf| {
                        buf.push_str(&format!("parseId<{brand}, {carrier}>("));
                        for (i, x) in args.iter().enumerate() {
                            if i > 0 {
                                buf.push_str(", ");
                            }
                            emit_expr_buf(buf, x, ctx, bound, false, subst);
                        }
                        buf.push_char(')');
                    });
                    return;
                }
            }
            buf.wrap_origin(*span, |buf| {
                emit_expr_buf(buf, callee, ctx, bound, false, subst);
                buf.push_char('(');
                for (i, x) in args.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    emit_expr_buf(buf, x, ctx, bound, false, subst);
                }
                buf.push_char(')');
            });
        }
        Expr::NamedArg { name, value, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_str(name);
                buf.push_char('=');
                emit_expr_buf(buf, value, ctx, bound, false, subst);
            });
        }
        Expr::With { base, fields, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_str("with(");
                emit_expr_buf(buf, base, ctx, bound, false, subst);
                for (k, v) in fields {
                    buf.push_str(&format!(", {k}="));
                    emit_expr_buf(buf, v, ctx, bound, false, subst);
                }
                buf.push_char(')');
            });
        }
        Expr::Match {
            subject,
            arms,
            span,
        } => {
            if let Some(handle) = match_handle_kind(subject, ctx, bound) {
                emit_handle_match_expr(buf, handle, arms, ctx, bound, style_val, subst, *span);
                return;
            }
            buf.wrap_origin(*span, |buf| {
                buf.push_str("match ");
                emit_expr_buf(buf, subject, ctx, bound, false, subst);
                buf.push_str(" { ");
                for (i, (p, e)) in arms.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    let mut inner = bound.clone();
                    collect_pattern_binders(p, &mut inner);
                    buf.push_str(&format!("case {} => ", emit_pattern(p)));
                    emit_expr_buf(buf, e, ctx, &inner, style_val, subst);
                }
                buf.push_str(" }");
            });
        }
        Expr::Lambda { params, body, span } => {
            let mut inner_bound = bound.clone();
            let mut inner_subst = subst.clone();
            for p in params {
                inner_bound.insert(p.clone());
                inner_subst.remove(p);
            }
            buf.wrap_origin(*span, |buf| {
                if params.len() == 1 {
                    buf.push_str(&format!("{} => ", params[0]));
                } else {
                    buf.push_str(&format!("({}) => ", params.join(", ")));
                }
                emit_expr_buf(buf, body, ctx, &inner_bound, false, &inner_subst);
            });
        }
        Expr::Record { fields, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_str("{ ");
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    buf.push_str(&format!("{k}: "));
                    emit_expr_buf(buf, v, ctx, bound, false, subst);
                }
                buf.push_str(" }");
            });
        }
        Expr::List { items, span } => {
            buf.wrap_origin(*span, |buf| {
                buf.push_char('[');
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    emit_expr_buf(buf, x, ctx, bound, false, subst);
                }
                buf.push_char(']');
            });
        }
    }
}

fn emit_light_dark(
    buf: &mut LineBuf<'_>,
    a: &Expr,
    b: &Expr,
    span: contract_slate::hir_api::Span,
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    subst: &BTreeMap<String, String>,
) {
    fn static_color(e: &Expr) -> Option<&str> {
        match e {
            Expr::HexColor(h, _) | Expr::Str(h, _) => Some(h.as_str()),
            _ => None,
        }
    }
    if let (Some(ca), Some(cb)) = (static_color(a), static_color(b)) {
        buf.push_origin(&format!("\"light-dark({ca}, {cb})\""), span);
    } else {
        buf.wrap_origin(span, |buf| {
            buf.push_str("`light-dark(${");
            emit_expr_buf(buf, a, ctx, bound, true, subst);
            buf.push_str("}, ${");
            emit_expr_buf(buf, b, ctx, bound, true, subst);
            buf.push_str("})`");
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_handle_match_expr(
    buf: &mut LineBuf<'_>,
    handle: HandleKind<'_>,
    arms: &[(MatchPattern, Expr)],
    ctx: &CompCtx,
    bound: &BTreeSet<String>,
    style_val: bool,
    subst: &BTreeMap<String, String>,
    span: contract_slate::hir_api::Span,
) {
    fn build_arm_expr(
        handle: HandleKind<'_>,
        pat: &MatchPattern,
        body: &Expr,
        ctx: &CompCtx,
        bound: &BTreeSet<String>,
        style_val: bool,
        subst: &BTreeMap<String, String>,
        fallback_expr: &str,
    ) -> String {
        let mut inner = bound.clone();
        collect_pattern_binders(pat, &mut inner);
        let body_s = emit_expr_with_subst(body, ctx, &inner, style_val, subst);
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
            let mut wrapped = body_s;
            if wants_val {
                let vb = &binders[0];
                let opt_expr = match handle {
                    HandleKind::Load(n) => format!("__res_current({n})"),
                    HandleKind::Send(n) => n.to_string(),
                };
                wrapped = format!(
                    "match {opt_expr} {{ case some({vb}) => {wrapped}, case none => {fallback_expr} }}"
                );
            }
            if let Some(eb) = err_binder {
                wrapped = format!(
                    "match failure({handle_name}) {{ case some({eb}) => {wrapped}, case none => {fallback_expr} }}"
                );
            }
            return wrapped;
        }
        body_s
    }

    let Some((last_pat, last_body)) = arms.last() else {
        buf.push_origin("none", span);
        return;
    };
    let mut inner_last = bound.clone();
    collect_pattern_binders(last_pat, &mut inner_last);
    let mut acc = emit_expr_with_subst(last_body, ctx, &inner_last, style_val, subst);
    acc = build_arm_expr(
        handle, last_pat, last_body, ctx, bound, style_val, subst, &acc,
    );
    for (pat, body) in arms[..arms.len() - 1].iter().rev() {
        let arm_s = build_arm_expr(handle, pat, body, ctx, bound, style_val, subst, &acc);
        if let Some(cond) = handle_arm_condition(handle, pat) {
            acc = format!("({cond} ? {arm_s} : {acc})");
        } else {
            acc = arm_s;
        }
    }
    buf.push_origin(&acc, span);
}

#[allow(dead_code)]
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
