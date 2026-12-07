//! JSX: elements, text, and the four view forms written in braces: a
//! condition (`c ? <A/> : <B/>`, `c && <A/>`), a list (`xs.map((x) =>
//! <A key={x.id}/>)`), an optional value (`match(o, { some: (v) => <A/>,
//! none: () => <B/> })`), and `children`. Anything else in braces is text.
//!
//! A braced form is read as an expression in which each JSX element stands
//! for itself by a placeholder; the expression's shape then says which view
//! form it is, and a placeholder anywhere else is refused.

use crate::diag_map::Refusal;
use crate::lexer::Tok;
use crate::parser::P;
use contract_syntax::{BinOp, Expr, Span};

type R<T> = Result<T, Refusal>;

/// The callee name a placeholder carries; its argument indexes the stash.
const PLACE: &str = "\u{0}jsx";

#[derive(Debug, Clone)]
pub enum Jsx {
    Element { tag: String, attrs: Vec<(String, Expr, Span)>, children: Vec<Jsx>, span: Span },
    Text(String, Span),
    Expr(Expr),
    Cond { cond: Expr, then: Vec<Jsx>, otherwise: Vec<Jsx>, span: Span },
    Map { list: Expr, var: String, index: Option<String>, body: Vec<Jsx>, span: Span },
    Match { subject: Expr, var: String, some: Vec<Jsx>, none: Vec<Jsx>, span: Span },
    Children(Span),
}

impl P<'_> {
    /// A component's returned view: one element or fragment.
    pub fn view_root(&mut self) -> R<Vec<Jsx>> {
        let open = self.expect("<")?;
        self.element(open)
    }

    /// After `<`: an element or a fragment, through its closing tag.
    pub fn element(&mut self, _open: Span) -> R<Vec<Jsx>> {
        self.nest(Self::element_inner)
    }

    fn element_inner(&mut self) -> R<Vec<Jsx>> {
        if self.eat(">")? {
            return self.children(None);
        }
        let (tag, span) = self.dashed()?;
        let mut attrs = Vec::new();
        loop {
            let t = self.peek()?;
            match t.tok {
                Tok::Punct("/") => {
                    self.next()?;
                    self.expect(">")?;
                    return Ok(vec![Jsx::Element { tag, attrs, children: Vec::new(), span }]);
                }
                Tok::Punct(">") => {
                    self.next()?;
                    let children = self.children(Some(&tag))?;
                    return Ok(vec![Jsx::Element { tag, attrs, children, span }]);
                }
                Tok::Punct("{") => {
                    return Err(Refusal::new(
                        "tsx-refused",
                        "the trial surface has no spread props: write each prop",
                        t.span,
                    ))
                }
                _ => {
                    let (name, at) = self.dashed()?;
                    let value = if self.eat("=")? {
                        let v = self.next()?;
                        match v.tok {
                            Tok::Str(s) => Expr::Str(s, v.span),
                            Tok::Punct("{") => {
                                let e = if self.arrow_ahead()? {
                                    let (params, body) = self.arrow()?;
                                    Expr::Arrow { params, body: Box::new(body), span: v.span }
                                } else {
                                    self.expr()?
                                };
                                self.expect("}")?;
                                e
                            }
                            other => {
                                return Err(Refusal::new(
                                    "tsx-expected",
                                    format!(
                                        "a prop's value is a string or `{{…}}`, found {}",
                                        crate::parser::describe(&other)
                                    ),
                                    v.span,
                                ))
                            }
                        }
                    } else {
                        Expr::Bool(true, at)
                    };
                    if attrs.iter().any(|(n, _, _)| *n == name) {
                        return Err(Refusal::new(
                            "tsx-duplicate-prop",
                            format!("`{name}` is written twice on <{tag}>"),
                            at,
                        ));
                    }
                    attrs.push((name, value, at));
                }
            }
        }
    }

    /// A name with dashes, as `aria-label` is written.
    fn dashed(&mut self) -> R<(String, Span)> {
        let (mut name, mut span) = self.name()?;
        loop {
            let t = self.peek()?;
            if t.tok != Tok::Punct("-") || t.span.col != span.end_col {
                return Ok((name, span));
            }
            self.next()?;
            let (more, at) = self.name()?;
            name = format!("{name}-{more}");
            span.end_col = at.end_col;
        }
    }

    /// Children through `</tag>` (or `</>` for a fragment).
    fn children(&mut self, tag: Option<&str>) -> R<Vec<Jsx>> {
        let mut out = Vec::new();
        loop {
            let (text, at) = self.lx.jsx_text();
            if let Some(t) = trim_jsx(&text) {
                out.push(Jsx::Text(t, at));
            }
            let t = self.next()?;
            match t.tok {
                Tok::Punct("<") if self.eat("/")? => {
                    let close = if self.peek()?.tok == Tok::Punct(">") {
                        None
                    } else {
                        Some(self.dashed()?.0)
                    };
                    self.expect(">")?;
                    if close.as_deref() != tag {
                        return Err(Refusal::new(
                            "tsx-close",
                            format!(
                                "`</{}>` closes `<{}>`",
                                close.unwrap_or_default(),
                                tag.unwrap_or_default()
                            ),
                            t.span,
                        ));
                    }
                    return Ok(out);
                }
                Tok::Punct("<") => out.extend(self.element(t.span)?),
                Tok::Punct("{") => {
                    if self.eat("}")? {
                        continue;
                    }
                    out.extend(self.braced()?);
                    self.expect("}")?;
                }
                _ => {
                    return Err(Refusal::new(
                        "tsx-close",
                        format!("`<{}>` is never closed", tag.unwrap_or_default()),
                        t.span,
                    ))
                }
            }
        }
    }

    /// The view form inside `{…}`.
    fn braced(&mut self) -> R<Vec<Jsx>> {
        let start = self.stash.len();
        let e = self.view_expr()?;
        let view = view_of(e, &self.stash);
        self.stash.truncate(start);
        view
    }

    /// An expression in which JSX may stand: `<` starts an element, which
    /// is stashed and stands in as a placeholder call.
    fn view_expr(&mut self) -> R<Expr> {
        let saved = self.jsx;
        self.jsx = true;
        let e = self.expr();
        self.jsx = saved;
        e
    }

    /// Read the element after `<` into the stash: its placeholder.
    pub fn placeholder(&mut self, open: Span) -> R<Expr> {
        let saved = self.jsx;
        self.jsx = false;
        let nodes = self.element(open);
        self.jsx = saved;
        self.stash.push(nodes?);
        let index = self.stash.len() - 1;
        Ok(Expr::Call(PLACE.into(), vec![Expr::Number(index as f64, open)], open))
    }
}

/// The view an expression in braces is.
fn view_of(e: Expr, stash: &[Vec<Jsx>]) -> R<Vec<Jsx>> {
    Ok(match e {
        Expr::Call(name, args, _) if name == PLACE => match args.as_slice() {
            [Expr::Number(i, _)] => stash[*i as usize].clone(),
            _ => unreachable!("a placeholder holds its index"),
        },
        Expr::None(_) => Vec::new(),
        Expr::Ident(name, span) if name == "children" => vec![Jsx::Children(span)],
        Expr::Ternary(cond, a, b, span) if holds_jsx(&a) || holds_jsx(&b) => {
            vec![Jsx::Cond {
                cond: plain(*cond)?,
                then: view_of(*a, stash)?,
                otherwise: view_of(*b, stash)?,
                span,
            }]
        }
        Expr::Binary(BinOp::And, cond, a, span) if holds_jsx(&a) => {
            vec![Jsx::Cond {
                cond: plain(*cond)?,
                then: view_of(*a, stash)?,
                otherwise: Vec::new(),
                span,
            }]
        }
        Expr::Call(name, mut args, span)
            if name == "map" && args.len() == 2 && holds_jsx(&args[1]) =>
        {
            let Some(Expr::Arrow { params, body, .. }) = args.pop() else {
                return Err(Refusal::new(
                    "tsx-map",
                    "`xs.map(…)` in a view takes `(x) => <Row key={x.id} … />`",
                    span,
                ));
            };
            let list = plain(args.pop().unwrap())?;
            let mut params = params.into_iter();
            let var = params.next().ok_or_else(|| {
                Refusal::new("tsx-map", "the callback names the item: `(x) => …`", span)
            })?;
            vec![Jsx::Map { list, var, index: params.next(), body: view_of(*body, stash)?, span }]
        }
        Expr::Match { subject, var, some, none, span } if holds_jsx(&some) || holds_jsx(&none) => {
            vec![Jsx::Match {
                subject: plain(*subject)?,
                var,
                some: view_of(*some, stash)?,
                none: view_of(*none, stash)?,
                span,
            }]
        }
        e => vec![Jsx::Expr(plain(e)?)],
    })
}

/// `e`, refused if JSX stands anywhere inside it.
fn plain(e: Expr) -> R<Expr> {
    if holds_jsx(&e) {
        return Err(Refusal::new("tsx-jsx-position", "JSX is a view: it stands as a child, in a condition's arms, a list's callback, or a match's arms, not inside a value", e.span()));
    }
    Ok(e)
}

fn holds_jsx(e: &Expr) -> bool {
    let any = |xs: &[Expr]| xs.iter().any(holds_jsx);
    match e {
        Expr::Call(name, args, _) => name == PLACE || any(args),
        Expr::Ternary(a, b, c, _) => holds_jsx(a) || holds_jsx(b) || holds_jsx(c),
        Expr::Binary(_, a, b, _) => holds_jsx(a) || holds_jsx(b),
        Expr::Unary(_, a, _)
        | Expr::Member(a, _, _)
        | Expr::Some(a, _)
        | Expr::NamedArg(_, a, _) => holds_jsx(a),
        Expr::Arrow { body, .. } => holds_jsx(body),
        Expr::Match { subject, some, none, .. } => {
            holds_jsx(subject) || holds_jsx(some) || holds_jsx(none)
        }
        Expr::List(xs, _) => any(xs),
        _ => false,
    }
}

/// JSX text as a person reads it: a run that spans lines loses its
/// indentation and blank edges, as the usual JSX transform does.
fn trim_jsx(text: &str) -> Option<String> {
    let out = if text.contains('\n') {
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        lines.join(" ")
    } else {
        text.to_string()
    };
    (!out.trim().is_empty()).then_some(out)
}
