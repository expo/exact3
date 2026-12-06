//! Record destructuring pattern parsing and syntax-position-safe capture-avoiding
//! view projection rewriting (`LLP 1217.004` R2/R3).

use super::*;
use std::collections::{HashMap, HashSet};

/// Maximum allowed nesting depth for `{ a: { b: { c: { d } } } }`.
const MAX_DESTRUCTURE_DEPTH: usize = 4;

impl Parser<'_> {
    /// Allocate a hygienic synthetic binding name (`__prefix#N`) filtered from
    /// user-facing suggestions and symbol definitions (`LLP 1217.004` R2).
    pub(super) fn fresh_hygienic(&mut self, prefix: &str) -> String {
        let id = self.synth;
        self.synth += 1;
        format!("__{prefix}#{id}")
    }

    /// Parse `{ field, field: alias, nested: { ... } }` (`LLP 1217.004` R2).
    pub(super) fn parse_record_pat(
        &mut self,
        depth: usize,
        seen_locals: &mut Vec<(String, Span)>,
    ) -> R<RecordPat> {
        let span = self.expect_punct("{")?;
        if depth >= MAX_DESTRUCTURE_DEPTH {
            return Err(SyntaxError {
                id: "syntax-destructure-depth",
                message: format!(
                    "record destructuring nests more than {MAX_DESTRUCTURE_DEPTH} levels deep"
                ),
                span,
            });
        }
        self.bracket_depth += 1;
        let res = (|| -> R<RecordPat> {
            let mut fields = Vec::new();
            while !self.at_punct("}") && !matches!(self.peek_kind(), TokenKind::Eof) {
                if self.at_punct("...") {
                    return self.err(
                        "syntax-no-record-rest",
                        "Contract shapes are closed records and do not support `...rest` destructuring patterns",
                    );
                }
                let (field, field_span) = self.field_name()?;
                if self.at_punct("=") {
                    return self.err(
                        "syntax-no-destructure-default",
                        format!(
                            "destructuring defaults `{field} = ...` are not supported: bind `{field}` and use `{field} ?? default`"
                        ),
                    );
                }
                let kind = if self.eat_punct(":") {
                    if self.at_punct("{") {
                        RecordPatKind::Nested(self.parse_record_pat(depth + 1, seen_locals)?)
                    } else {
                        let (local, lspan) = self.ident()?;
                        if super::names::is_reserved(&local) {
                            return Err(SyntaxError {
                                id: "syntax-keyword-as-value",
                                message: format!(
                                    "`{local}` is reserved in Contract and cannot be a local name"
                                ),
                                span: lspan,
                            });
                        }
                        if let Some((_, first)) = seen_locals.iter().find(|(n, _)| n == &local) {
                            return Err(SyntaxError {
                                id: "syntax-duplicate-declaration",
                                message: format!(
                                    "`{local}` is bound twice in the same pattern (first at line {})",
                                    first.line
                                ),
                                span: lspan,
                            });
                        }
                        seen_locals.push((local.clone(), lspan));
                        RecordPatKind::Bind {
                            name: local,
                            span: lspan,
                        }
                    }
                } else {
                    if super::names::is_reserved(&field) {
                        return Err(SyntaxError {
                            id: "syntax-keyword-as-value",
                            message: format!(
                                "`{field}` is reserved in Contract: rename it when destructuring, e.g. `{{ {field}: value }}`"
                            ),
                            span: field_span,
                        });
                    }
                    if let Some((_, first)) = seen_locals.iter().find(|(n, _)| n == &field) {
                        return Err(SyntaxError {
                            id: "syntax-duplicate-declaration",
                            message: format!(
                                "`{field}` is bound twice in the same pattern (first at line {})",
                                first.line
                            ),
                            span: field_span,
                        });
                    }
                    seen_locals.push((field.clone(), field_span));
                    RecordPatKind::Bind {
                        name: field.clone(),
                        span: field_span,
                    }
                };
                fields.push(RecordPatField {
                    field,
                    field_span,
                    kind,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            let close = self.expect_punct("}")?;
            if fields.is_empty() {
                return Err(SyntaxError {
                    id: "syntax-empty-destructure",
                    message: "empty destructuring pattern `{}` binds no fields".into(),
                    span,
                });
            }
            let full_span = Span {
                end_col: if close.line == span.line {
                    close.end_col
                } else {
                    span.end_col
                },
                ..span
            };
            Ok(RecordPat {
                fields,
                span: full_span,
            })
        })();
        self.bracket_depth = self.bracket_depth.saturating_sub(1);
        res
    }

    /// Whether the upcoming tokens inside `call_args` are a bare unparenthesized
    /// destructuring arrow `{ ... } =>` (refused with `syntax-arrow-destructure-parens`).
    pub(super) fn bare_brace_arrow_ahead(&self) -> bool {
        if !self.at_punct("{") {
            return false;
        }
        let mut depth = 0usize;
        let mut k = 0usize;
        while self.pos + k < self.tokens.len() {
            match &self.tokens[self.pos + k].kind {
                TokenKind::Punct("{") => depth += 1,
                TokenKind::Punct("}") => {
                    depth -= 1;
                    if depth == 0 {
                        return self
                            .tokens
                            .get(self.pos + k + 1)
                            .is_some_and(|t| matches!(t.kind, TokenKind::Punct("=>")));
                    }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            k += 1;
        }
        false
    }
}

/// Build `Expr::Member(...Expr::Member(Expr::Ident(base), f0)..., fk)` preserving `span`.
pub(super) fn build_member_chain(base: &str, chain: &[(String, Span)], span: Span) -> Expr {
    let mut expr = Expr::Ident(base.to_owned(), span);
    for (field, _) in chain {
        expr = Expr::Member(Box::new(expr), field.clone(), span);
    }
    expr
}

/// Capture-avoiding, syntax-position-safe projection rewrite over view nodes (`LLP 1217.004` R3).
pub(super) fn rewrite_nodes_pat(
    nodes: &mut [Node],
    synth: &str,
    pat: &RecordPat,
    shadowed_extra: Option<&str>,
) {
    let map: HashMap<String, Vec<String>> = pat
        .bound_paths()
        .into_iter()
        .map(|(local, _, chain)| (local, chain.into_iter().map(|(f, _)| f).collect()))
        .collect();
    let mut shadowed = HashSet::new();
    if let Some(extra) = shadowed_extra {
        shadowed.insert(extra.to_owned());
    }
    let mut r = PatRewriter {
        synth,
        map: &map,
        shadowed,
    };
    r.nodes(nodes);
}

/// Capture-avoiding, syntax-position-safe projection rewrite over one expression (`key=`).
pub(super) fn rewrite_expr_pat(
    expr: &mut Expr,
    synth: &str,
    pat: &RecordPat,
    shadowed_extra: Option<&str>,
) {
    let map: HashMap<String, Vec<String>> = pat
        .bound_paths()
        .into_iter()
        .map(|(local, _, chain)| (local, chain.into_iter().map(|(f, _)| f).collect()))
        .collect();
    let mut shadowed = HashSet::new();
    if let Some(extra) = shadowed_extra {
        shadowed.insert(extra.to_owned());
    }
    let mut r = PatRewriter {
        synth,
        map: &map,
        shadowed,
    };
    r.expr(expr);
}

struct PatRewriter<'a> {
    synth: &'a str,
    map: &'a HashMap<String, Vec<String>>,
    shadowed: HashSet<String>,
}

impl PatRewriter<'_> {
    fn push_shadow(&mut self, names: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut added = Vec::new();
        for name in names {
            if self.shadowed.insert(name.clone()) {
                added.push(name);
            }
        }
        added
    }

    fn pop_shadow(&mut self, added: Vec<String>) {
        for name in added {
            self.shadowed.remove(&name);
        }
    }

    fn nodes(&mut self, nodes: &mut [Node]) {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    positional,
                    attrs,
                    children,
                    ..
                } => {
                    for p in positional {
                        if !is_scroll_document(tag, p)
                            && !is_input_switch(tag, p)
                            && !is_input_multiple(tag, p)
                        {
                            self.expr(p);
                        }
                    }
                    let canvas = tag == "canvas";
                    for a in attrs {
                        self.element_attr(canvas, a);
                    }
                    self.nodes(children);
                }
                Node::Use { args, children, .. } => {
                    for arg in args {
                        self.expr(&mut arg.value);
                    }
                    self.nodes(children);
                }
                Node::Children { .. } => {}
                Node::When {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    self.expr(cond);
                    self.nodes(then);
                    self.nodes(otherwise);
                }
                Node::Each {
                    var,
                    index,
                    list,
                    key,
                    body,
                    pat,
                    ..
                } => {
                    self.expr(list);
                    let mut binds = vec![var.clone()];
                    if let Some(i) = index {
                        binds.push(i.clone());
                    }
                    if let Some(p) = pat {
                        binds.extend(p.bound_names().into_iter().map(|(n, _)| n));
                    }
                    let added = self.push_shadow(binds);
                    self.expr(key);
                    self.nodes(body);
                    self.pop_shadow(added);
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    pat,
                    ..
                } => {
                    self.expr(subject);
                    let mut binds = vec![some.0.clone()];
                    if let Some(p) = pat {
                        binds.extend(p.bound_names().into_iter().map(|(n, _)| n));
                    }
                    let added = self.push_shadow(binds);
                    self.nodes(&mut some.1);
                    self.pop_shadow(added);
                    self.nodes(none);
                }
            }
        }
    }

    fn element_attr(&mut self, canvas: bool, a: &mut Attr) {
        match a.name.as_str() {
            "class" => self.class_expr(&mut a.value),
            "style" if !matches!(a.value, Expr::Str(..)) => self.style_expr(&mut a.value),
            "animation-timeline" | "animationTimeline" => {
                if !matches!(a.value, Expr::Ident(..)) {
                    self.expr(&mut a.value);
                }
            }
            "surface" if canvas => {
                if let Expr::Call(_, args, _) = &mut a.value {
                    for arg in args {
                        self.expr(arg);
                    }
                } else {
                    self.expr(&mut a.value);
                }
            }
            _ => self.expr(&mut a.value),
        }
    }

    fn class_expr(&mut self, value: &mut Expr) {
        match value {
            Expr::Ident(..) => {}
            Expr::Ternary(cond, yes, no, _) => {
                self.expr(cond);
                self.class_expr(yes);
                self.class_expr(no);
            }
            other => self.expr(other),
        }
    }

    fn style_expr(&mut self, value: &mut Expr) {
        match value {
            Expr::None(_) | Expr::Ident(..) => {}
            Expr::Member(base, _, _) if matches!(base.as_ref(), Expr::Ident(..)) => {}
            Expr::Call(_, args, _) => {
                for arg in args {
                    self.expr(arg);
                }
            }
            Expr::List(items, _) => {
                for item in items {
                    self.style_expr(item);
                }
            }
            Expr::Ternary(cond, yes, no, _) => {
                self.expr(cond);
                self.style_expr(yes);
                self.style_expr(no);
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                ..
            } => {
                self.expr(subject);
                let added = self.push_shadow([var.clone()]);
                self.style_expr(some);
                self.pop_shadow(added);
                self.style_expr(none);
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    let added = self.push_shadow(arm.bindings.clone());
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard);
                    }
                    self.style_expr(&mut arm.body);
                    self.pop_shadow(added);
                }
            }
            other => self.expr(other),
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        match e {
            Expr::Ident(name, span) => {
                if !self.shadowed.contains(name) {
                    if let Some(chain) = self.map.get(name) {
                        let span = *span;
                        let mut out = Expr::Ident(self.synth.to_owned(), span);
                        for field in chain {
                            out = Expr::Member(Box::new(out), field.clone(), span);
                        }
                        *e = out;
                    }
                }
            }
            Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) => {}
            Expr::Template(parts, _) => {
                for p in parts {
                    if let TemplatePart::Expr(inner) = p {
                        self.expr(inner);
                    }
                }
            }
            Expr::List(items, _) => {
                for item in items {
                    self.expr(item);
                }
            }
            Expr::Some(inner, _)
            | Expr::Member(inner, _, _)
            | Expr::NamedArg(_, inner, _)
            | Expr::Unary(_, inner, _)
            | Expr::Typed(inner, _, _)
            | Expr::ParseId { expr: inner, .. } => self.expr(inner),
            Expr::Call(_, args, _) | Expr::EnumVariant { args, .. } => {
                for arg in args {
                    self.expr(arg);
                }
            }
            Expr::Binary(_, a, b, _) => {
                self.expr(a);
                self.expr(b);
            }
            Expr::Ternary(c, y, n, _) => {
                self.expr(c);
                self.expr(y);
                self.expr(n);
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                ..
            } => {
                self.expr(subject);
                let added = self.push_shadow([var.clone()]);
                self.expr(some);
                self.pop_shadow(added);
                self.expr(none);
            }
            Expr::EnumMatch { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    let added = self.push_shadow(arm.bindings.clone());
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&mut arm.body);
                    self.pop_shadow(added);
                }
            }
            Expr::Arrow {
                params,
                param_pats,
                body,
                ..
            } => {
                let mut binds = params.clone();
                for p in param_pats.iter().flatten() {
                    binds.extend(p.bound_names().into_iter().map(|(n, _)| n));
                }
                let added = self.push_shadow(binds);
                self.expr(body);
                self.pop_shadow(added);
            }
            Expr::Let {
                name,
                value,
                body,
                pat,
                ..
            } => {
                self.expr(value);
                let mut binds = vec![name.clone()];
                if let Some(p) = pat {
                    binds.extend(p.bound_names().into_iter().map(|(n, _)| n));
                }
                let added = self.push_shadow(binds);
                self.expr(body);
                self.pop_shadow(added);
            }
        }
    }
}
