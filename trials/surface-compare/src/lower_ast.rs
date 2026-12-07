//! The trial surface's tree as Contract's `File`, every node keeping the
//! span it was written at. From here the two surfaces share every pass:
//! types, analysis, lowering, the plan and the runner.
//!
//! What the spelling changes: a `const` in a component is a derived value
//! unless it calls `state`, `resource`, `mutation` or `task`; an inner
//! function is an action; JSX text is an element's text; `onPress` is
//! `press`; `className` is `class`; a camel-case prop is CSS's dashed name;
//! `{c ? <A/> : <B/>}` is `if`, `{xs.map((x) => <A key={k}/>)}` is `for`.

use crate::diag_map::Refusal;
use crate::expr::UNTYPED;
use crate::jsx::Jsx;
use crate::parser::{Comp, Item, Member, Module};
use contract_syntax::*;
use std::collections::HashMap;

type R<T> = Result<T, Refusal>;

/// Lower a parsed module to Contract's tree.
pub fn lower(m: &Module) -> R<File> {
    let aliases: HashMap<String, TypeExpr> = (m.items.iter())
        .filter_map(|i| match i {
            Item::Alias { name, ty } => Some((name.clone(), ty.clone())),
            _ => None,
        })
        .collect();
    let l = Lower { aliases };
    let mut file = File::default();
    for item in &m.items {
        match item {
            Item::Alias { .. } => {}
            Item::Record { name, fields, span } => file.shapes.push(ShapeDecl {
                name: name.clone(),
                fields: l.fields(fields),
                span: *span,
            }),
            Item::Union { name, variants, span } => file.enums.push(EnumDecl {
                name: name.clone(),
                variants: (variants.iter())
                    .map(|(n, f, s)| VariantDecl { name: n.clone(), fields: l.fields(f), span: *s })
                    .collect(),
                span: *span,
            }),
            Item::Fn { name, params, ret, body, span } => file.fns.push(FnDecl {
                name: name.clone(),
                params: l.params(params),
                ret: l.ty(ret),
                body: l.fill(body.clone(), Some(ret)),
                span: *span,
            }),
            Item::Routes { slot, rows, span } => {
                file.routes = Some(RoutesDecl {
                    slot: slot.clone(),
                    fields: Vec::new(),
                    rows: rows.iter().map(route).collect::<R<_>>()?,
                    redirects: Vec::new(),
                    span: *span,
                })
            }
            Item::Source { name, params, shape, lines, span } => file.sources.push(SourceDecl {
                name: name.clone(),
                params: l.params(params),
                shape: l.ty(shape),
                lines: lines.iter().map(|(k, v, s)| source_line(k, v, *s)).collect::<R<_>>()?,
                span: *span,
            }),
            Item::Style { name, rows, span } => file.styles.push(StyleDecl {
                name: name.clone(),
                attrs: (rows.iter())
                    .map(|(k, v, s)| Ok(attr(&css_name(k), v.clone(), *s)))
                    .collect::<R<_>>()?,
                span: *span,
            }),
            Item::Component(c) => file.components.push(l.component(c)?),
        }
    }
    Ok(file)
}

struct Lower {
    aliases: HashMap<String, TypeExpr>,
}

fn attr(name: &str, value: Expr, span: Span) -> Attr {
    Attr { name: name.into(), value, span, written: true }
}

/// A route row. Its path, `/book/:id: uint`, and the query after its `?`,
/// `page: uint = 1 & sort: string = newest`, are Contract's own spelling
/// inside the string, read by Contract's parser so the two cannot differ.
fn route(r: &crate::parser::Route) -> R<RouteDecl> {
    let (path, query) = r.pattern.split_once('?').unwrap_or((&r.pattern, ""));
    let query = if query.trim().is_empty() { String::new() } else { format!(" ?{query}") };
    let row = format!("routes nav\n  {} {path:?}{query}\n", r.name);
    let parsed = contract_syntax::parse(&row).ok().and_then(|f| f.routes);
    let Some(mut row) = parsed.and_then(|routes| routes.rows.into_iter().next()) else {
        return Err(Refusal::new("tsx-routes", "a route's path starts with `/` and names its parameters `:id`, or `:id: uint` with a type; a query after `?` is `page: uint = 1 & sort: string = newest`", r.span));
    };
    // The string gives a path and a query only: no other row's syntax.
    let other = row.notfound || row.split || !row.fields.is_empty();
    let other = other || row.presentation.is_some() || row.component.is_some();
    if !path.starts_with('/') || r.pattern.contains(['\n', '"', '\\']) || other {
        return Err(Refusal::new(
            "tsx-routes",
            "a route's path starts with `/` and its query holds parameters only",
            r.span,
        ));
    }
    row.path_params.iter_mut().for_each(|p| p.span = r.span);
    row.query_params.iter_mut().for_each(|q| q.span = r.span);
    Ok(RouteDecl { parent: r.parent, tab: r.tab, span: r.span, ..row })
}

fn source_line(key: &str, value: &Expr, span: Span) -> R<SourceLine> {
    let word = |e: &Expr| match e {
        Expr::Str(s, _) => Ok(SourceWord::Quoted(s.clone())),
        Expr::Number(n, _) => Ok(SourceWord::Number(format!("{n}"))),
        Expr::Ident(w, _) => Ok(SourceWord::Bare(w.clone())),
        _ => Err(Refusal::new(
            "tsx-source",
            "a source's request line holds strings, numbers and words",
            e.span(),
        )),
    };
    let words = match value {
        Expr::List(items, _) => items.iter().map(word).collect::<R<_>>()?,
        one => vec![word(one)?],
    };
    Ok(SourceLine { key: key.into(), words, span })
}

/// `backgroundColor` is `background-color`; `testId` is kept.
fn css_name(name: &str) -> String {
    if name == "testId" || name.contains('-') {
        return name.into();
    }
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl Lower {
    fn ty(&self, t: &TypeExpr) -> TypeExpr {
        match t {
            TypeExpr::Named(n, _) => self.aliases.get(n).cloned().unwrap_or_else(|| t.clone()),
            TypeExpr::Option(e, s) => TypeExpr::Option(Box::new(self.ty(e)), *s),
            TypeExpr::List(e, s) => TypeExpr::List(Box::new(self.ty(e)), *s),
            other => other.clone(),
        }
    }

    fn fields(&self, fields: &[Field]) -> Vec<Field> {
        fields.iter().map(|f| Field { ty: self.ty(&f.ty), ..f.clone() }).collect()
    }

    fn params(&self, params: &[Param]) -> Vec<Param> {
        params
            .iter()
            .map(|p| Param { ty: p.ty.as_ref().map(|t| self.ty(t)), ..p.clone() })
            .collect()
    }

    /// `e`, its object literals named by the type `want` expects of them.
    /// One left unnamed reaches the checker as a call of `{}`, which
    /// `diag_map` answers with the spelling that names it.
    fn fill(&self, e: Expr, want: Option<&TypeExpr>) -> Expr {
        match (e, want.map(|t| self.ty(t))) {
            (Expr::Call(name, args, span), Some(TypeExpr::Named(t, _))) if name == UNTYPED => {
                Expr::Call(t, args, span)
            }
            (Expr::List(items, span), Some(TypeExpr::List(elem, _))) => {
                Expr::List(items.into_iter().map(|x| self.fill(x, Some(&elem))).collect(), span)
            }
            (Expr::Ternary(c, a, b, span), want) => {
                let (a, b) = (self.fill(*a, want.as_ref()), self.fill(*b, want.as_ref()));
                Expr::Ternary(c, Box::new(a), Box::new(b), span)
            }
            (e, _) => e,
        }
    }

    fn component(&self, c: &Comp) -> R<Component> {
        let mut out = Component {
            name: c.name.clone(),
            props: self.params(&c.props),
            slot: c.slot,
            span: c.span,
            ..Default::default()
        };
        let mut typed: HashMap<String, TypeExpr> = HashMap::new();
        for m in &c.members {
            if let Member::State { name, ty: Some(t), .. } = m {
                typed.insert(name.clone(), self.ty(t));
            }
        }
        for m in &c.members {
            match m {
                Member::State { name, ty, init, span } => {
                    let init = self.fill(init.clone(), ty.as_ref());
                    let expr = match ty {
                        Some(t) => Expr::Typed(Box::new(init), self.ty(t), *span),
                        None => init,
                    };
                    out.states.push(Binding { name: name.clone(), expr, span: *span });
                }
                Member::Derive { name, expr, span } => out.derives.push(Binding {
                    name: name.clone(),
                    expr: expr.clone(),
                    span: *span,
                }),
                Member::Resource { name, source, args, shape, when, span } => {
                    out.resources.push(ResourceDecl {
                        name: name.clone(),
                        source: source.clone(),
                        args: args.clone(),
                        identity: None,
                        shape: self.ty(shape),
                        placeholder: None,
                        each: None,
                        transient: false,
                        keep: false,
                        gate: when.clone(),
                        span: *span,
                    })
                }
                Member::Mutation { name, shape, mode, refreshes, then, span } => {
                    out.mutations.push(MutationDecl {
                        name: name.clone(),
                        shape: self.ty(shape),
                        mode: *mode,
                        refreshes: refreshes.clone(),
                        then: then.clone(),
                        span: *span,
                    })
                }
                Member::Action { name, params, body, span } => out.actions.push(Action {
                    name: name.clone(),
                    params: self.params(params),
                    requires: Vec::new(),
                    body: self.stmts(body, &typed),
                    span: *span,
                }),
                Member::Task { name, kind, ms, action, when, key, span } => out.tasks.push(Task {
                    name: name.clone(),
                    kind: if kind == "every" { TaskKind::Every } else { TaskKind::After },
                    gate: when.clone(),
                    key: key.clone(),
                    timer: (ms.clone(), action.0.clone(), action.1),
                    options: Vec::new(),
                    span: *span,
                }),
            }
        }
        out.view = self.nodes(&c.view)?;
        Ok(out)
    }

    /// Statements, an assignment's object literals named by its state's type.
    fn stmts(&self, body: &[Stmt], typed: &HashMap<String, TypeExpr>) -> Vec<Stmt> {
        let block = |b: &[Stmt]| self.stmts(b, typed);
        (body.iter())
            .map(|s| match s {
                Stmt::Assign { target, expr, span } => {
                    let expr = self.fill(expr.clone(), typed.get(target));
                    Stmt::Assign { target: target.clone(), expr, span: *span }
                }
                Stmt::If { cond, then, otherwise, span } => {
                    let (then, otherwise) = (block(then), block(otherwise));
                    Stmt::If { cond: cond.clone(), then, otherwise, span: *span }
                }
                Stmt::Match { subject, some, none, span } => {
                    let (some, none) = ((some.0.clone(), block(&some.1)), block(none));
                    Stmt::Match { subject: subject.clone(), some, none, span: *span }
                }
                other => other.clone(),
            })
            .collect()
    }

    fn nodes(&self, view: &[Jsx]) -> R<Vec<Node>> {
        let mut out = Vec::new();
        for j in view {
            out.push(match j {
                Jsx::Element { .. } => self.element(j, None)?,
                // Text among elements is a `text` element of its own.
                Jsx::Text(..) | Jsx::Expr(..) => {
                    let span = text_span(j);
                    Node::Element {
                        tag: "text".into(),
                        positional: vec![self.text(std::slice::from_ref(j))],
                        attrs: Vec::new(),
                        children: Vec::new(),
                        span,
                        instance: 0,
                    }
                }
                Jsx::Children(span) => Node::Children { span: *span },
                Jsx::Cond { cond, then, otherwise, span } => Node::When {
                    tag: 0,
                    cond: cond.clone(),
                    then: self.nodes(then)?,
                    otherwise: self.nodes(otherwise)?,
                    span: *span,
                },
                Jsx::Map { list, var, index, body, span } => {
                    let [item @ Jsx::Element { attrs, .. }] = body.as_slice() else {
                        return Err(Refusal::new(
                            "tsx-map",
                            "a list's callback returns one element, with `key={…}`",
                            *span,
                        ));
                    };
                    let Some((_, key, _)) = attrs.iter().find(|(n, _, _)| n == "key") else {
                        return Err(Refusal::new(
                            "tsx-key",
                            "a list's item needs `key={…}`, a value that names it among the others",
                            *span,
                        ));
                    };
                    Node::Each {
                        tag: 0,
                        var: var.clone(),
                        index: index.clone(),
                        list: list.clone(),
                        key: key.clone(),
                        body: vec![self.element(item, Some("key"))?],
                        span: *span,
                    }
                }
                Jsx::Match { subject, var, some, none, span } => Node::Match {
                    tag: 0,
                    subject: subject.clone(),
                    some: (var.clone(), self.nodes(some)?),
                    none: self.nodes(none)?,
                    span: *span,
                },
            });
        }
        Ok(out)
    }

    /// An element, without the prop `skip` (a list item's `key`).
    fn element(&self, j: &Jsx, skip: Option<&str>) -> R<Node> {
        let Jsx::Element { tag, attrs, children, span } = j else { unreachable!("an element") };
        let component = crate::expr::upper(tag);
        let mut out = Vec::new();
        for (name, value, at) in attrs.iter().filter(|(n, _, _)| Some(n.as_str()) != skip) {
            if name == "key" {
                return Err(Refusal::new("tsx-key", "`key` names a list's item: it is written on the element a `.map` callback returns", *at));
            }
            let (name, value) = match name.strip_prefix("on").filter(|r| crate::expr::upper(r)) {
                Some(event) if !component => (event.to_ascii_lowercase(), handler(value)?),
                _ if matches!(value, Expr::Arrow { .. }) => (name.clone(), handler(value)?),
                _ if name == "className" => ("class".into(), value.clone()),
                _ if component => (name.clone(), value.clone()),
                _ => (css_name(name), value.clone()),
            };
            out.push(attr(&name, value, *at));
        }
        let texts = children.iter().all(|c| matches!(c, Jsx::Text(..) | Jsx::Expr(..)));
        if component {
            return Ok(Node::Use {
                name: tag.clone(),
                args: out,
                children: self.nodes(children)?,
                span: *span,
            });
        }
        let (mut positional, mut children) = match (texts, children.is_empty()) {
            (true, false) => (vec![self.text(children)], Vec::new()),
            _ => (Vec::new(), self.nodes(children)?),
        };
        // Contract's normal form, as its parser writes it: a button's
        // label is a text child, and `hN` is a text of role heading.
        if tag == "button" && positional.len() == 1 {
            let label = Node::Element {
                tag: "text".into(),
                positional: std::mem::take(&mut positional),
                attrs: Vec::new(),
                children: Vec::new(),
                span: *span,
                instance: 0,
            };
            children.insert(0, label);
        }
        let level = tag
            .strip_prefix('h')
            .and_then(|n| n.parse::<u8>().ok())
            .filter(|n| (1..=6).contains(n));
        let tag = match level {
            Some(n) => {
                if let Some(a) =
                    out.iter().find(|a| matches!(a.name.as_str(), "role" | "aria-level"))
                {
                    return Err(Refusal::new(
                        "tsx-heading",
                        format!("an `{tag}` is a heading of level {n}: drop its `{}`", a.name),
                        a.span,
                    ));
                }
                out.push(attr("role", Expr::Str("heading".into(), *span), *span));
                out.push(attr("aria-level", Expr::Number(n.into(), *span), *span));
                "text".to_string()
            }
            None => tag.clone(),
        };
        Ok(Node::Element { tag, positional, attrs: out, children, span: *span, instance: 0 })
    }

    /// Text children as one value: a string, an expression, or a template.
    fn text(&self, parts: &[Jsx]) -> Expr {
        match parts {
            [Jsx::Text(t, span)] => Expr::Str(t.clone(), *span),
            [Jsx::Expr(e)] => e.clone(),
            _ => Expr::Template(
                (parts.iter())
                    .map(|p| match p {
                        Jsx::Text(t, _) => TemplatePart::Text(t.clone()),
                        Jsx::Expr(e) => TemplatePart::Expr(e.clone()),
                        _ => unreachable!("text parts"),
                    })
                    .collect(),
                text_span(&parts[0]),
            ),
        }
    }
}

fn text_span(j: &Jsx) -> Span {
    match j {
        Jsx::Text(_, s) => *s,
        Jsx::Expr(e) => e.span(),
        _ => Span::default(),
    }
}

/// An event handler: a handler's name, or an arrow that calls one. An
/// arrow that passes its own parameters on is the handler itself.
fn handler(value: &Expr) -> R<Expr> {
    let Expr::Arrow { params, body, span } = value else {
        return Ok(value.clone());
    };
    match &**body {
        Expr::Call(f, args, at) if args.len() >= params.len() => {
            let (lead, tail) = args.split_at(args.len() - params.len());
            let passed = tail.iter().zip(params).all(|(a, p)| matches!(a, Expr::Ident(n, _) if n == p));
            match (passed, lead.is_empty()) {
                (true, true) if !params.is_empty() => Ok(Expr::Ident(f.clone(), *at)),
                (true, _) => Ok(Expr::Call(f.clone(), lead.to_vec(), *at)),
                (false, _) => Err(Refusal::new("tsx-handler", "a handler's arrow passes its own parameters last and unchanged: `onInput={(v) => edit(id, v)}`", *span)),
            }
        }
        _ => Err(Refusal::new("tsx-handler", "an event handler calls one handler function: `onPress={() => save(id)}`, or names it, `onPress={save}`", *span)),
    }
}
