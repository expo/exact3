//! A component: a function whose props are destructured, whose `const`s
//! are its state, derived values, resources, mutations and tasks, whose
//! inner functions are its event handlers, and which returns its view.
//! Handlers are Contract's actions: every read sees the state before the
//! handler ran, and the writes publish together.

use crate::diag_map::{why_not, Refusal};
use crate::lexer::Tok;
use crate::parser::{Comp, Member, P};
use contract_syntax::{Expr, MutationMode, Param, Span, Stmt, TypeExpr};

type R<T> = Result<T, Refusal>;

/// A declaration's options, each key once, in the order written.
type Options = Vec<(String, Expr)>;

/// The option `key`, taken out of `opts`.
fn take(opts: &mut Options, key: &str) -> Option<Expr> {
    opts.iter().position(|(k, _)| k == key).map(|at| opts.remove(at).1)
}

impl P<'_> {
    pub fn component(&mut self, name: String, span: Span) -> R<Comp> {
        let (props, slot) = self.props()?;
        self.expect("{")?;
        let mut members = Vec::new();
        loop {
            let t = self.next()?;
            let Tok::Ident(w) = t.tok else {
                return Err(Refusal::new(
                    "tsx-component",
                    "a component's body is `const`s, handler functions, then `return (…)`",
                    t.span,
                ));
            };
            match w.as_str() {
                "const" | "let" => members.push(self.member()?),
                "function" => {
                    let (name, span) = self.name()?;
                    let params = self.params()?;
                    let body = self.block()?;
                    members.push(Member::Action { name, params, body, span });
                }
                "return" => break,
                w => {
                    return Err(Refusal::new(
                        "tsx-refused",
                        format!("`{w}` in a component body: {}", why_not(w)),
                        t.span,
                    ))
                }
            }
        }
        let paren = self.eat("(")?;
        let view = self.view_root()?;
        if paren {
            self.expect(")")?;
        }
        self.eat(";")?;
        self.expect("}")?;
        Ok(Comp { name, props, slot, members, view, span })
    }

    /// `()` or `({ a, b }: { a: T; b: U })`; a `children` prop is the slot.
    fn props(&mut self) -> R<(Vec<Param>, bool)> {
        self.expect("(")?;
        if self.eat(")")? {
            return Ok((Vec::new(), false));
        }
        let t = self.peek()?;
        if let Tok::Ident(w) = &t.tok {
            return Err(Refusal::new("tsx-props", format!("destructure the props: `function C({{ title }}: {{ title: string }})`, not `{w}`"), t.span));
        }
        self.expect("{")?;
        let mut names = Vec::new();
        while !self.eat("}")? {
            names.push(self.name()?.0);
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        self.expect(":")?;
        self.expect("{")?;
        let (mut props, mut slot) = (Vec::new(), false);
        while !self.eat("}")? {
            let (name, span) = self.name()?;
            self.expect(":")?;
            if name == "children" {
                self.name()?;
                slot = true;
            } else {
                props.push(Param { name, ty: Some(self.type_expr()?), span });
            }
            if !(self.eat(";")? || self.eat(",")?) {
                self.expect("}")?;
                break;
            }
        }
        self.expect(")")?;
        let typed: Vec<&str> =
            props.iter().map(|p| p.name.as_str()).chain(slot.then_some("children")).collect();
        if names.iter().any(|n| !typed.contains(&n.as_str())) || names.len() != typed.len() {
            return Err(self
                .refuse("tsx-props", "the destructured props and their type name the same props"));
        }
        Ok((props, slot))
    }

    /// `name = state(…) | resource<T>(…) | mutation<T>(…) | task(…) | expr`.
    fn member(&mut self) -> R<Member> {
        if self.peek()?.tok == Tok::Punct("[") {
            return Err(self.refuse("tsx-hook", "the trial surface has no hooks: write `const count = state(0)` and assign `count = count + 1` in a handler"));
        }
        let (name, span) = self.name()?;
        self.expect("=")?;
        let t = self.peek()?;
        let word = match &t.tok {
            Tok::Ident(w) => w.clone(),
            _ => String::new(),
        };
        // A hook is called: `useThing(…)`. `user.name` and `used` are values.
        let hook = word
            .strip_prefix("use")
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase()));
        if hook && self.call_ahead(1)? {
            return Err(Refusal::new(
                "tsx-hook",
                format!("the trial surface has no hooks such as `{word}`: {}", why_not("use")),
                t.span,
            ));
        }
        let declared = matches!(word.as_str(), "state" | "resource" | "mutation" | "task");
        let m = if declared && self.call_ahead(1)? {
            self.next()?;
            let ty = if self.eat("<")? {
                let ty = self.type_expr()?;
                self.expect(">")?;
                Some(ty)
            } else {
                None
            };
            self.expect("(")?;
            let needs = |ty: Option<TypeExpr>, what: &str| {
                ty.ok_or_else(|| {
                    Refusal::new(
                        "tsx-type",
                        format!("`{what}` names the type it holds: `{what}<T>(…)`"),
                        t.span,
                    )
                })
            };
            match word.as_str() {
                "state" => {
                    let init = self.expr()?;
                    Member::State { name, ty, init, span }
                }
                "resource" => {
                    let shape = needs(ty, "resource")?;
                    let (source, args) = match self.expr()? {
                        Expr::Call(source, args, _) => (source, args),
                        _ => {
                            return Err(Refusal::new(
                                "tsx-resource",
                                "a resource reads one source call: `resource<T>(load(id))`",
                                t.span,
                            ))
                        }
                    };
                    let mut opts = self.options("resource", &["when"])?;
                    let when = take(&mut opts, "when");
                    Member::Resource { name, source, args, shape, when, span }
                }
                "mutation" => {
                    let shape = needs(ty, "mutation")?;
                    let (mut mode, mut refreshes, mut then) =
                        (MutationMode::Newest, Vec::new(), None);
                    let opts = if self.peek()?.tok == Tok::Punct(")") {
                        Vec::new()
                    } else {
                        self.options_inner("mutation", &["then", "refreshes", "mode"])?
                    };
                    for (k, v) in opts {
                        match (k.as_str(), v) {
                            ("then", Expr::Ident(a, s)) => then = Some((a, s)),
                            ("refreshes", Expr::List(items, _)) => {
                                for i in items {
                                    let Expr::Ident(r, s) = i else {
                                        return Err(Refusal::new(
                                            "tsx-mutation",
                                            "`refreshes` lists resources by name",
                                            t.span,
                                        ));
                                    };
                                    refreshes.push((r, s));
                                }
                            }
                            ("mode", Expr::Str(m, _)) if m == "queue" => mode = MutationMode::Queue,
                            ("mode", Expr::Str(m, _)) if m == "parallel" => {
                                mode = MutationMode::Parallel
                            }
                            (_, v) => {
                                let shape = "a mutation's options are `{ then: handler, refreshes: [resource], mode: \"queue\" | \"parallel\" }`";
                                return Err(Refusal::new("tsx-mutation", shape, v.span()));
                            }
                        }
                    }
                    Member::Mutation { name, shape, mode, refreshes, then, span }
                }
                _ => {
                    let (kind, mut args, at) = match self.expr()? {
                        Expr::Call(k, a, s)
                            if matches!(k.as_str(), "every" | "after") && a.len() == 2 =>
                        {
                            (k, a, s)
                        }
                        _ => return Err(Refusal::new(
                            "tsx-task",
                            "a task is `task(every(ms, handler))` or `task(after(ms, handler))`",
                            t.span,
                        )),
                    };
                    let Expr::Ident(action, s) = args.pop().unwrap() else {
                        return Err(Refusal::new(
                            "tsx-task",
                            "a task's handler is named, not written in place",
                            at,
                        ));
                    };
                    let mut opts = self.options("task", &["when", "key"])?;
                    Member::Task {
                        name,
                        kind,
                        ms: args.pop().unwrap(),
                        action: (action, s),
                        when: take(&mut opts, "when"),
                        key: take(&mut opts, "key"),
                        span,
                    }
                }
            }
        } else {
            Member::Derive { name, expr: self.expr()?, span }
        };
        if !matches!(m, Member::Derive { .. }) {
            self.expect(")")?;
        }
        self.eat(";")?;
        Ok(m)
    }

    /// Whether a call, `(` or `<T>(`, follows the next `skip` tokens.
    fn call_ahead(&mut self, skip: usize) -> R<bool> {
        let mark = self.lx.mark();
        for _ in 0..skip {
            self.next()?;
        }
        let t = self.next()?.tok;
        self.lx.reset(mark);
        Ok(matches!(t, Tok::Punct("(" | "<")))
    }

    /// `, { key: value, … }` after a declaration's first argument, if any.
    fn options(&mut self, what: &str, allowed: &[&str]) -> R<Options> {
        if !self.eat(",")? || self.peek()?.tok == Tok::Punct(")") {
            return Ok(Vec::new());
        }
        self.options_inner(what, allowed)
    }

    /// `{ key: value, … }`: each key one of `allowed`, written once.
    fn options_inner(&mut self, what: &str, allowed: &[&str]) -> R<Options> {
        self.expect("{")?;
        let mut out = Vec::new();
        while !self.eat("}")? {
            let (k, at) = self.name()?;
            if !allowed.contains(&k.as_str()) {
                let list: Vec<String> = allowed.iter().map(|a| format!("`{a}`")).collect();
                let message = format!("a {what} takes {}, not `{k}`", list.join(", "));
                return Err(Refusal::new("tsx-option", message, at));
            }
            if out.iter().any(|(seen, _)| *seen == k) {
                return Err(Refusal::new("tsx-option", format!("`{k}` is written twice"), at));
            }
            self.expect(":")?;
            out.push((k, self.expr()?));
            if !self.eat(",")? {
                self.expect("}")?;
                break;
            }
        }
        Ok(out)
    }

    /// `{ statement* }`.
    fn block(&mut self) -> R<Vec<Stmt>> {
        self.nest(Self::block_inner)
    }

    fn block_inner(&mut self) -> R<Vec<Stmt>> {
        self.expect("{")?;
        let mut out = Vec::new();
        while !self.eat("}")? {
            out.push(self.stmt()?);
        }
        Ok(out)
    }

    fn stmt(&mut self) -> R<Stmt> {
        let t = self.next()?;
        let span = t.span;
        let Tok::Ident(w) = t.tok else {
            return Err(Refusal::new(
                "tsx-statement",
                format!("expected a statement, found {}", crate::parser::describe(&t.tok)),
                span,
            ));
        };
        match w.as_str() {
            "const" => {
                let (name, span) = self.name()?;
                self.expect("=")?;
                let expr = self.expr()?;
                self.eat(";")?;
                return Ok(Stmt::Let { name, expr, span });
            }
            "if" => return self.stmt_if(span),
            "for" | "while" | "do" | "switch" | "try" | "throw" | "return" | "let" | "var"
            | "await" | "break" | "continue" | "function" => {
                return Err(Refusal::new(
                    "tsx-refused",
                    format!("`{w}` in an event handler: {}", why_not(&w)),
                    span,
                ));
            }
            _ => {}
        }
        let next = self.next()?;
        let stmt = match next.tok {
            Tok::Punct("=") => Stmt::Assign { target: w, expr: self.expr()?, span },
            Tok::Punct(op @ ("+=" | "-=" | "++" | "--")) => {
                return Err(Refusal::new(
                    "tsx-refused",
                    format!("the trial surface has no `{op}`: write `{w} = {w} {} …`", &op[..1]),
                    next.span,
                ));
            }
            Tok::Punct("(") => self.call_stmt(w, span)?,
            Tok::Punct(".") => {
                return Err(Refusal::new("tsx-refused", format!("`{w}.…` changes a value in place, which the trial surface does not do: assign a new value, `{w} = …`"), next.span));
            }
            other => {
                return Err(Refusal::new(
                    "tsx-statement",
                    format!(
                        "expected `=` or `(` after `{w}`, found {}",
                        crate::parser::describe(&other)
                    ),
                    next.span,
                ))
            }
        };
        self.eat(";")?;
        Ok(stmt)
    }

    /// The `if` after `else`, already read.
    fn stmt_if(&mut self, span: Span) -> R<Stmt> {
        self.expect("(")?;
        let cond = self.expr()?;
        self.expect(")")?;
        let then = self.block()?;
        let otherwise = match self.eat_word("else")? {
            true if self.eat_word("if")? => vec![self.nest(|p| p.stmt_if(span))?],
            true => self.block()?,
            false => Vec::new(),
        };
        Ok(Stmt::If { cond, then, otherwise, span })
    }

    /// `send(m, source(args))`, `refresh(r)`, `match(x, { some: (v) => {…},
    /// none: () => {…} })`, or a call of a handler or a platform command.
    fn call_stmt(&mut self, name: String, span: Span) -> R<Stmt> {
        Ok(match name.as_str() {
            "send" => {
                let (target, _) = self.name()?;
                self.expect(",")?;
                let Expr::Call(source, args, _) = self.expr()? else {
                    return Err(Refusal::new(
                        "tsx-send",
                        "`send(mutation, source(args))` sends one source call",
                        span,
                    ));
                };
                self.expect(")")?;
                Stmt::Send { target, source, args, span }
            }
            "refresh" => {
                let (target, _) = self.name()?;
                self.expect(")")?;
                Stmt::Refresh { target, span }
            }
            "match" => {
                let subject = self.expr()?;
                self.expect(",")?;
                self.expect("{")?;
                let (mut some, mut none) = (None, None);
                while !self.eat("}")? {
                    let (arm, at) = self.name()?;
                    self.expect(":")?;
                    let params = self.arrow_params()?;
                    let body = self.block()?;
                    match (arm.as_str(), params.as_slice()) {
                        ("some", [v]) => some = Some((v.clone(), body)),
                        ("none", []) => none = Some(body),
                        _ => return Err(Refusal::new(
                            "tsx-match",
                            "a handler's `match` takes `some: (v) => {…}` and `none: () => {…}`",
                            at,
                        )),
                    }
                    self.eat(",")?;
                }
                self.expect(")")?;
                let (Some(some), Some(none)) = (some, none) else {
                    return Err(Refusal::new(
                        "tsx-match",
                        "a handler's `match` needs both `some` and `none`",
                        span,
                    ));
                };
                Stmt::Match { subject, some, none, span }
            }
            _ => Stmt::Command { name, args: self.args()?, span },
        })
    }
}
