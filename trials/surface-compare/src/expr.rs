//! Expressions of the trial surface, built directly as Contract's
//! expressions: the two surfaces share one expression semantics, so only
//! the spelling is read here. `a ?? b` and `a?.f` are Contract's option
//! `match`; `===` is `==`, which compares by value.

use crate::diag_map::Refusal;
use crate::lexer::{Lexer, Part, Tok};
use crate::parser::P;
use contract_syntax::{BinOp, EnumMatchArm, Expr, Span, TemplatePart, UnOp};

/// The name an object literal carries until its type is known.
pub const UNTYPED: &str = "{}";

/// How deep expressions, elements and blocks may nest, together.
pub const MAX_DEPTH: u32 = 64;

type R<T> = Result<T, Refusal>;

impl P<'_> {
    pub fn expr(&mut self) -> R<Expr> {
        self.nest(Self::ternary)
    }

    /// `read` one level deeper. Expressions, unary operators, JSX elements
    /// and statement blocks share one limit, so no text overflows the stack.
    pub fn nest<T>(&mut self, read: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_DEPTH {
            return Err(self.refuse(
                "tsx-depth",
                format!("this nests more than {MAX_DEPTH} deep: name the inner parts with a `const`, a handler or a component"),
            ));
        }
        self.depth += 1;
        let out = read(self);
        self.depth -= 1;
        out
    }

    fn ternary(&mut self) -> R<Expr> {
        let cond = self.binary(0)?;
        if !self.eat("?")? {
            return Ok(cond);
        }
        let a = self.expr()?;
        self.expect(":")?;
        let b = self.expr()?;
        let span = cond.span();
        Ok(Expr::Ternary(Box::new(cond), Box::new(a), Box::new(b), span))
    }

    fn binary(&mut self, min: u8) -> R<Expr> {
        let mut left = self.unary()?;
        loop {
            let t = self.peek()?;
            let (op, prec) = match t.tok {
                Tok::Punct("??") => (None, 0),
                Tok::Punct("||") => (Some(BinOp::Or), 1),
                Tok::Punct("&&") => (Some(BinOp::And), 2),
                Tok::Punct("===" | "==") => (Some(BinOp::Eq), 3),
                Tok::Punct("!==" | "!=") => (Some(BinOp::Ne), 3),
                Tok::Punct("<") => (Some(BinOp::Lt), 4),
                Tok::Punct("<=") => (Some(BinOp::Le), 4),
                Tok::Punct(">") => (Some(BinOp::Gt), 4),
                Tok::Punct(">=") => (Some(BinOp::Ge), 4),
                Tok::Punct("+") => (Some(BinOp::Add), 5),
                Tok::Punct("-") => (Some(BinOp::Sub), 5),
                Tok::Punct("*") => (Some(BinOp::Mul), 6),
                Tok::Punct("/") => (Some(BinOp::Div), 6),
                Tok::Punct("%") => (Some(BinOp::Rem), 6),
                Tok::Punct(p @ ("|" | "&")) => {
                    return Err(Refusal::new(
                        "tsx-refused",
                        format!(
                        "the trial surface has no bitwise `{p}`: write `{p}{p}` for a condition"
                    ),
                        t.span,
                    ))
                }
                _ => return Ok(left),
            };
            if prec < min {
                return Ok(left);
            }
            self.next()?;
            let right = self.binary(prec + 1)?;
            let span = left.span();
            left = match op {
                Some(op) => Expr::Binary(op, Box::new(left), Box::new(right), span),
                None => self.otherwise(left, right),
            };
        }
    }

    /// `a ?? d`: the option's value, else `d`. After `a?.f`, the chain's
    /// own `match` takes `d` as its `none` arm.
    fn otherwise(&mut self, left: Expr, right: Expr) -> Expr {
        match left {
            Expr::Match { subject, var, some, none, span } if matches!(*none, Expr::None(_)) => {
                let some = match *some {
                    Expr::Some(inner, _) => inner,
                    other => Box::new(other),
                };
                Expr::Match { subject, var, some, none: Box::new(right), span }
            }
            left => {
                let span = left.span();
                let var = self.fresh();
                Expr::Match {
                    subject: Box::new(left),
                    some: Box::new(Expr::Ident(var.clone(), span)),
                    var,
                    none: Box::new(right),
                    span,
                }
            }
        }
    }

    fn unary(&mut self) -> R<Expr> {
        let t = self.peek()?;
        let op = match t.tok {
            Tok::Punct("!") => UnOp::Not,
            Tok::Punct("-") => UnOp::Neg,
            Tok::Punct(p @ ("++" | "--")) => {
                let sign = &p[..1];
                return Err(Refusal::new("tsx-refused", format!("the trial surface has no `{p}`: write `n = n {sign} 1` in an event handler"), t.span));
            }
            Tok::Ident(ref w)
                if matches!(
                    w.as_str(),
                    "await" | "new" | "typeof" | "delete" | "void" | "this"
                ) =>
            {
                return Err(Refusal::new(
                    "tsx-refused",
                    format!("the trial surface has no `{w}`: {}", crate::diag_map::why_not(w)),
                    t.span,
                ));
            }
            _ => return self.postfix(),
        };
        self.next()?;
        let e = self.nest(Self::unary)?;
        Ok(match (op, e) {
            (UnOp::Neg, Expr::Number(n, _)) => Expr::Number(-n, t.span),
            (op, e) => Expr::Unary(op, Box::new(e), t.span),
        })
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let t = self.peek()?;
            match t.tok {
                Tok::Punct("[") if self.touching(&e, t.span) => {
                    return Err(Refusal::new("tsx-refused", "the trial surface has no `xs[i]`: write `xs.at(i) ?? fallback`, an option that is absent past the end", t.span));
                }
                Tok::Punct(p @ ("." | "?.")) => {
                    self.next()?;
                    let (field, span) = self.name()?;
                    let called = self.peek()?.tok == Tok::Punct("(");
                    if let (".", Expr::Ident(ty, _)) = (p, &e) {
                        if upper(ty) && upper(&field) {
                            let args = if called {
                                self.next()?;
                                self.args()?
                            } else {
                                Vec::new()
                            };
                            e = Expr::EnumVariant {
                                enum_name: ty.clone(),
                                variant: field,
                                args,
                                span,
                            };
                            continue;
                        }
                    }
                    let chained = p == "?.";
                    let (var, receiver) = if chained {
                        let v = self.fresh();
                        (Some((v.clone(), e)), Expr::Ident(v, span))
                    } else {
                        (None, e)
                    };
                    let mut read = if called {
                        self.next()?;
                        let mut args = vec![receiver];
                        args.extend(self.args()?);
                        Expr::Call(field, args, span)
                    } else if field == "length" {
                        Expr::Call(field, vec![receiver], span)
                    } else {
                        Expr::Member(Box::new(receiver), field, span)
                    };
                    if let Some((var, subject)) = var {
                        read = Expr::Match {
                            subject: Box::new(subject),
                            var,
                            some: Box::new(Expr::Some(Box::new(read), span)),
                            none: Box::new(Expr::None(span)),
                            span,
                        };
                    }
                    e = read;
                }
                Tok::Ident(ref w) if w == "as" => {
                    self.next()?;
                    let (ty, span) = self.name()?;
                    e = match e {
                        Expr::Call(name, args, at) if name == UNTYPED => Expr::Call(ty, args, at),
                        _ => return Err(Refusal::new("tsx-refused", format!("`as {ty}` names an object literal's type only; the trial surface has no casts"), span)),
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    fn touching(&self, e: &Expr, next: Span) -> bool {
        e.span().line == next.line
    }

    fn primary(&mut self) -> R<Expr> {
        if self.arrow_ahead()? {
            let t = self.peek()?;
            return Err(Refusal::new("tsx-refused", "a function value is written only as a list callback (`xs.map((x) => …)`) or an event handler (`onPress={() => save()}`)", t.span));
        }
        let t = self.next()?;
        let span = t.span;
        Ok(match t.tok {
            Tok::Num(n) => Expr::Number(n, span),
            Tok::Str(s) => Expr::Str(s, span),
            Tok::Template(parts) => self.template(parts, span)?,
            Tok::Punct("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                e
            }
            Tok::Punct("[") => {
                let mut items = Vec::new();
                while !self.eat("]")? {
                    if self.peek()?.tok == Tok::Punct("...") {
                        return Err(self.refuse("tsx-refused", "the trial surface has no spread: write `xs.concat([x])` for `[...xs, x]`"));
                    }
                    items.push(self.expr()?);
                    if !self.eat(",")? {
                        self.expect("]")?;
                        break;
                    }
                }
                Expr::List(items, span)
            }
            Tok::Punct("{") => self.object(span)?,
            Tok::Punct("<") if self.jsx => self.placeholder(span)?,
            Tok::Punct("<") => {
                return Err(Refusal::new("tsx-jsx-position", "JSX is a view: it is written in `return (…)` and its children, not inside a value", span));
            }
            Tok::Ident(w) => self.word(w, span)?,
            other => {
                return Err(Refusal::new(
                    "tsx-expected",
                    format!("expected an expression, found {}", crate::parser::describe(&other)),
                    span,
                ))
            }
        })
    }

    fn word(&mut self, w: String, span: Span) -> R<Expr> {
        Ok(match w.as_str() {
            "true" => Expr::Bool(true, span),
            "false" => Expr::Bool(false, span),
            "null" | "undefined" => Expr::None(span),
            "function" | "class" | "async" | "let" | "var" | "const" => {
                return Err(Refusal::new(
                    "tsx-refused",
                    format!(
                        "`{w}` cannot be written inside a value: {}",
                        crate::diag_map::why_not(&w)
                    ),
                    span,
                ))
            }
            "some" if self.eat("(")? => {
                let e = self.expr()?;
                self.expect(")")?;
                Expr::Some(Box::new(e), span)
            }
            "match" if self.eat("(")? => self.match_expr(span)?,
            _ if self.eat("(")? => Expr::Call(w, self.args()?, span),
            _ => Expr::Ident(w, span),
        })
    }

    /// `match(x, { some: (v) => a, none: () => b })`, or over a tagged
    /// union, one arm per variant: `{ Ok: (value) => a, Failed: () => b }`.
    fn match_expr(&mut self, span: Span) -> R<Expr> {
        let subject = self.expr()?;
        self.expect(",")?;
        self.expect("{")?;
        let mut arms = Vec::new();
        while !self.eat("}")? {
            let (name, at) = self.name()?;
            self.expect(":")?;
            let (params, body) = self.arrow()?;
            arms.push(EnumMatchArm {
                qualifier: None,
                variant: name,
                bindings: params,
                body,
                span: at,
            });
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        self.eat(",")?;
        self.expect(")")?;
        let option = arms.len() == 2 && arms[0].variant == "some" && arms[1].variant == "none";
        if option && arms[0].bindings.len() == 1 && arms[1].bindings.is_empty() {
            let mut arms = arms.into_iter();
            let (some, none) = (arms.next().unwrap(), arms.next().unwrap());
            return Ok(Expr::Match {
                subject: Box::new(subject),
                var: some.bindings[0].clone(),
                some: Box::new(some.body),
                none: Box::new(none.body),
                span,
            });
        }
        if arms.iter().any(|a| !upper(&a.variant)) {
            return Err(Refusal::new("tsx-match", "`match(x, {…})` takes `some: (v) => …, none: () => …` for an optional value, or one arm per variant of a union (`Ok: (value) => …`)", span));
        }
        Ok(Expr::EnumMatch { subject: Box::new(subject), arms, span })
    }

    /// `{ k: v, … }`, typed later by `as T` or by where it is written.
    fn object(&mut self, span: Span) -> R<Expr> {
        let mut fields = Vec::new();
        while !self.eat("}")? {
            if self.peek()?.tok == Tok::Punct("...") {
                return Err(self.refuse(
                    "tsx-refused",
                    "the trial surface has no object spread: write every field",
                ));
            }
            let (name, at) = self.name()?;
            let value = if self.eat(":")? { self.expr()? } else { Expr::Ident(name.clone(), at) };
            fields.push(Expr::NamedArg(name, Box::new(value), at));
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        Ok(Expr::Call(UNTYPED.into(), fields, span))
    }

    /// Call arguments after `(`, through `)`; a callback is an arrow.
    pub fn args(&mut self) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.eat(")")? {
            if self.arrow_ahead()? {
                let span = self.peek()?.span;
                let (params, body) = self.arrow()?;
                out.push(Expr::Arrow { params, body: Box::new(body), span });
            } else {
                out.push(self.expr()?);
            }
            if !self.eat(",")? {
                self.expect(")")?;
                break;
            }
        }
        Ok(out)
    }

    /// Whether `x =>`, `() =>` or `(a, b) =>` starts here.
    pub fn arrow_ahead(&mut self) -> R<bool> {
        let mark = self.lx.mark();
        let found = (|| -> R<bool> {
            match self.next()?.tok {
                Tok::Ident(_) => return Ok(self.next()?.tok == Tok::Punct("=>")),
                Tok::Punct("(") => {}
                _ => return Ok(false),
            }
            loop {
                match self.next()?.tok {
                    Tok::Punct(")") => return Ok(self.next()?.tok == Tok::Punct("=>")),
                    Tok::Ident(_) | Tok::Punct(",") => {}
                    Tok::Punct(":") => {
                        self.type_expr()?;
                    }
                    _ => return Ok(false),
                }
            }
        })();
        self.lx.reset(mark);
        Ok(found.unwrap_or(false))
    }

    /// An arrow whose body is one expression: its parameters and body.
    pub fn arrow(&mut self) -> R<(Vec<String>, Expr)> {
        let params = self.arrow_params()?;
        let t = self.peek()?;
        if t.tok == Tok::Punct("{") {
            return Err(Refusal::new("tsx-refused", "a callback returns one expression: write `(x) => x.done`, not a block of statements", t.span));
        }
        Ok((params, self.expr()?))
    }

    pub fn arrow_params(&mut self) -> R<Vec<String>> {
        let mut params = Vec::new();
        if let Tok::Ident(w) = self.peek()?.tok {
            self.next()?;
            params.push(w);
        } else {
            self.expect("(")?;
            while !self.eat(")")? {
                params.push(self.name()?.0);
                if self.eat(":")? {
                    self.type_expr()?;
                }
                if !self.eat(",")? {
                    self.expect(")")?;
                    break;
                }
            }
        }
        self.expect("=>")?;
        Ok(params)
    }

    fn template(&mut self, parts: Vec<Part>, span: Span) -> R<Expr> {
        let mut out = Vec::new();
        for p in parts {
            match p {
                Part::Text(t) => out.push(TemplatePart::Text(t)),
                Part::Expr(mark) => {
                    let outer = std::mem::replace(&mut self.lx, Lexer::from(self.text, mark));
                    let e = self.expr().and_then(|e| self.expect("}").map(|_| e));
                    self.lx = outer;
                    out.push(TemplatePart::Expr(e?));
                }
            }
        }
        Ok(Expr::Template(out, span))
    }

    fn fresh(&mut self) -> String {
        self.fresh += 1;
        format!("__v{}", self.fresh)
    }
}

pub fn upper(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase())
}
