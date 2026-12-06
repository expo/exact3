//! The declarations whose clauses follow a call or a shape: `resource` (its
//! source, list, context, placeholder and whether its answer is kept),
//! `mutation` (its reply, what it refreshes, its `then`, and whether its sends
//! wait their turn) and `task` (its schedule).

use super::*;

impl Parser<'_> {
    /// `mutation NAME as shape T [latest | queue | parallel | drop] [refreshes a, b] [then action]`
    /// with optional indented `on ok[(v)]`, `on failed[(e)]`, `on cancelled` lifecycle blocks.
    /// Clauses after `as shape T` may appear in any order, on the same line or continued indented
    /// lines (`LLP 1216.000` D4/D5).
    pub(super) fn mutation(&mut self) -> R<(MutationDecl, Vec<Action>, Option<Task>)> {
        let span = self.expect_word("mutation")?;
        let name = self.named_ident(span)?;
        self.expect_word("as")?;
        self.expect_word("shape")?;
        let shape = self.type_expr()?;
        let mut continued = false;
        let mut mode: Option<(MutationMode, Span)> = None;
        let mut refreshes: Option<(Vec<(String, Span)>, Span)> = None;
        let mut then: Option<(String, Span)> = None;
        loop {
            if let Some((word, m)) = [
                ("latest", MutationMode::Newest),
                ("queue", MutationMode::Queue),
                ("parallel", MutationMode::Parallel),
                ("drop", MutationMode::Drop),
            ]
            .into_iter()
            .find(|(w, _)| self.clause_ahead(w, &mut continued))
            {
                let mspan = self.next().span;
                if mode.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-expected-newline",
                        message: format!(
                            "`{word}` conflicts with an earlier concurrency mode: a mutation takes at most one of `latest`, `queue`, `parallel`, or `drop`"
                        ),
                        span: mspan,
                    });
                }
                mode = Some((m, mspan));
                continue;
            }
            if self.clause_ahead("refreshes", &mut continued) {
                let rspan = self.next().span;
                if refreshes.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-expected-newline",
                        message: "`refreshes` appears more than once on the same mutation".into(),
                        span: rspan,
                    });
                }
                let mut list = Vec::new();
                loop {
                    list.push(self.ident()?);
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                if matches!(self.peek_kind(), TokenKind::Ident(word)
                if !matches!(
                    word.as_str(),
                    "latest" | "queue" | "parallel" | "drop" | "refreshes" | "then" | "on"
                )) {
                    return self.err(
                        "syntax-expected-newline",
                        "separate refreshed resources with commas: `refreshes board, feed`",
                    );
                }
                refreshes = Some((list, rspan));
                continue;
            }
            if self.clause_ahead("then", &mut continued) {
                let then_span = self.next().span;
                if then.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-expected-newline",
                        message: "`then` appears more than once on the same mutation".into(),
                        span: then_span,
                    });
                }
                then = Some(self.named_ident(then_span).map(|n| (n, then_span))?);
                continue;
            }
            break;
        }
        self.newline()?;
        let mut on_ok: Option<(Option<String>, Vec<Stmt>, Span)> = None;
        let mut on_failed: Option<(Option<String>, Vec<Stmt>, Span)> = None;
        let mut on_cancelled: Option<(Vec<Stmt>, Span)> = None;
        let has_on_block = if continued {
            true
        } else if matches!(self.peek_kind(), TokenKind::Indent)
            && matches!(self.peek2(), TokenKind::Ident(w) if w == "on")
        {
            self.next();
            true
        } else {
            false
        };
        if has_on_block {
            loop {
                while matches!(self.peek_kind(), TokenKind::Newline) {
                    self.next();
                }
                if matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
                    if matches!(self.peek_kind(), TokenKind::Dedent) {
                        self.next();
                    }
                    break;
                }
                if !self.at_ident("on") {
                    return self.err(
                        "syntax-expected",
                        format!(
                            "a mutation's continued lines hold `latest`, `queue`, `parallel`, `drop`, `refreshes …`, `then …`, or `on ok|failed|cancelled`; found {}",
                            describe(self.peek_kind())
                        ),
                    );
                }
                let on_span = self.next().span;
                let (kind, kspan) = self.ident()?;
                match kind.as_str() {
                    "ok" => {
                        if let Some((_, _, first)) = &on_ok {
                            return duplicate("mutation handler", "on ok", on_span, *first);
                        }
                        let binder = if self.eat_punct("(") {
                            let (b, _) = self.ident()?;
                            self.expect_punct(")")?;
                            Some(b)
                        } else {
                            None
                        };
                        self.newline()?;
                        let body = self.required_stmt_block(kspan, "on ok", span)?;
                        on_ok = Some((binder, body, on_span));
                    }
                    "failed" => {
                        if let Some((_, _, first)) = &on_failed {
                            return duplicate("mutation handler", "on failed", on_span, *first);
                        }
                        let binder = if self.eat_punct("(") {
                            let (b, _) = self.ident()?;
                            self.expect_punct(")")?;
                            Some(b)
                        } else {
                            None
                        };
                        self.newline()?;
                        let body = self.required_stmt_block(kspan, "on failed", span)?;
                        on_failed = Some((binder, body, on_span));
                    }
                    "cancelled" => {
                        if let Some((_, first)) = &on_cancelled {
                            return duplicate("mutation handler", "on cancelled", on_span, *first);
                        }
                        self.newline()?;
                        let body = self.required_stmt_block(kspan, "on cancelled", span)?;
                        on_cancelled = Some((body, on_span));
                    }
                    _ => {
                        return Err(SyntaxError {
                            id: "syntax-expected",
                            message: format!(
                                "expected `on ok[(v)]`, `on failed[(e)]`, or `on cancelled`, found `on {kind}`"
                            ),
                            span: kspan,
                        });
                    }
                }
            }
        }
        let mut synth_actions = Vec::new();
        let mut synth_task = None;
        if on_ok.is_some() || on_cancelled.is_some() {
            let synth_name = format!("__on_{name}");
            let (ok_var, ok_body) = match on_ok {
                Some((v, stmts, _)) => (v.unwrap_or_else(|| "__ok".into()), stmts),
                None => ("__ok".into(), Vec::new()),
            };
            let cancel_body = on_cancelled.map(|(stmts, _)| stmts).unwrap_or_default();
            let mut body = vec![Stmt::If {
                cond: Expr::Unary(
                    UnOp::Not,
                    Box::new(Expr::Call(
                        "failed".into(),
                        vec![Expr::Ident(name.clone(), span)],
                        span,
                    )),
                    span,
                ),
                then: vec![Stmt::Match {
                    subject: Expr::Ident(name.clone(), span),
                    some: (ok_var, ok_body),
                    none: cancel_body,
                    span,
                }],
                otherwise: Vec::new(),
                span,
            }];
            if let Some((then_name, then_span)) = then.take() {
                body.push(Stmt::Command {
                    name: then_name,
                    args: Vec::new(),
                    span: then_span,
                });
            }
            then = Some((synth_name.clone(), span));
            synth_actions.push(Action {
                name: synth_name,
                params: Vec::new(),
                requires: Vec::new(),
                body,
                span,
            });
        }
        if let Some((err_var, err_body, fspan)) = on_failed {
            let fail_action = format!("__on_failed_{name}");
            let body = if let Some(ev) = err_var {
                vec![Stmt::Match {
                    subject: Expr::Call(
                        "failure".into(),
                        vec![Expr::Ident(name.clone(), fspan)],
                        fspan,
                    ),
                    some: (ev, err_body),
                    none: Vec::new(),
                    span: fspan,
                }]
            } else {
                err_body
            };
            synth_actions.push(Action {
                name: fail_action.clone(),
                params: Vec::new(),
                requires: Vec::new(),
                body,
                span: fspan,
            });
            synth_task = Some(Task {
                name: format!("__on_failed_task_{name}"),
                kind: TaskKind::After,
                gate: Some(Expr::Call(
                    "failed".into(),
                    vec![Expr::Ident(name.clone(), fspan)],
                    fspan,
                )),
                key: None,
                timer: (Expr::Number(1.0, fspan), fail_action, fspan),
                options: Vec::new(),
                span: fspan,
            });
        }
        Ok((
            MutationDecl {
                name,
                shape,
                mode: mode.map_or(MutationMode::Newest, |(m, _)| m),
                refreshes: refreshes.map_or_else(Vec::new, |(r, _)| r),
                then,
                span,
            },
            synth_actions,
            synth_task,
        ))
    }

    pub(super) fn resource(&mut self) -> R<ResourceDecl> {
        let span = self.expect_word("resource")?;
        let name = self.named_ident(span)?;
        self.expect_punct("=")?;
        let source = self.source_ident(span)?;
        self.expect_punct("(")?;
        let mut args = self.call_args()?;
        let mut continued = false;
        let mut each: Option<ResourceEach> = None;
        let mut with_args: Option<(Vec<Expr>, Span)> = None;
        let mut gate: Option<(Expr, Span)> = None;
        let mut shape: Option<(TypeExpr, Span)> = None;
        let mut placeholder: Option<Placeholder> = None;
        let mut transient = false;
        let mut keep = false;
        loop {
            if self.clause_ahead("for", &mut continued) {
                let at = self.next().span;
                if let Some(first) = &each {
                    return duplicate("resource clause", "for", at, first.span);
                }
                let item = self.named_ident(at)?;
                self.expect_word("in")?;
                let list = self.expr()?;
                let key = if self.at_ident("key") {
                    self.next();
                    self.expect_punct("=")?;
                    Some(self.expr()?)
                } else {
                    None
                };
                each = Some(ResourceEach {
                    item,
                    list,
                    key,
                    span: at,
                });
                continue;
            }
            if self.clause_ahead("with", &mut continued) {
                let at = self.next().span;
                if let Some((_, first)) = &with_args {
                    return duplicate("resource clause", "with", at, *first);
                }
                if each.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-resource-for-with",
                        message: "a resource over a list takes no `with`: write the context among the call's arguments".into(),
                        span: at,
                    });
                }
                let mut ctx = Vec::new();
                loop {
                    ctx.push(self.expr()?);
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                with_args = Some((ctx, at));
                continue;
            }
            if self.clause_ahead("when", &mut continued) {
                let at = self.next().span;
                if let Some((_, first)) = &gate {
                    return duplicate("resource clause", "when", at, *first);
                }
                gate = Some((self.expr()?, at));
                continue;
            }
            if self.clause_ahead("as", &mut continued) {
                let at = self.next().span;
                if let Some((_, first)) = &shape {
                    return duplicate("resource clause", "as shape", at, *first);
                }
                self.expect_word("shape")?;
                shape = Some((self.type_expr()?, at));
                continue;
            }
            if self.clause_ahead("else", &mut continued) {
                let at = self.next().span;
                if let Some(first) = &placeholder {
                    return duplicate("resource clause", "else", at, first.span);
                }
                if each.is_some() {
                    return Err(SyntaxError {
                        id: "syntax-resource-for-else",
                        message: "a resource over a list takes no `else`: each element shows its shape's zero until its answer".into(),
                        span: at,
                    });
                }
                let pspan = self.peek().span;
                if !matches!(self.peek_kind(), TokenKind::Ident(_)) {
                    return self.err(
                        "syntax-placeholder-call",
                        "a resource's `else` is a call: `else empty()` is its shape's zero (`[]` for a list, `\"\"` for text), with `field=constant` overrides for a record, or `else source(values…)`",
                    );
                }
                let psource = self.source_ident(pspan)?;
                self.expect_punct("(")?;
                let pargs = self.call_args()?;
                placeholder = Some(Placeholder {
                    source: psource,
                    args: pargs,
                    span: pspan,
                });
                continue;
            }
            if self.clause_ahead("transient", &mut continued) {
                let at = self.next().span;
                if transient {
                    return duplicate("resource clause", "transient", at, span);
                }
                transient = true;
                continue;
            }
            if self.clause_ahead("keep", &mut continued) {
                let at = self.next().span;
                if keep {
                    return duplicate("resource clause", "keep", at, span);
                }
                keep = true;
                continue;
            }
            break;
        }
        if each.is_some() {
            if let Some((_, at)) = with_args {
                return Err(SyntaxError {
                    id: "syntax-resource-for-with",
                    message: "a resource over a list takes no `with`: write the context among the call's arguments".into(),
                    span: at,
                });
            }
            if let Some(p) = &placeholder {
                return Err(SyntaxError {
                    id: "syntax-resource-for-else",
                    message: "a resource over a list takes no `else`: each element shows its shape's zero until its answer".into(),
                    span: p.span,
                });
            }
        }
        let identity = with_args.map(|(ctx, _)| {
            let start = args.len();
            args.extend(ctx);
            start
        });
        self.newline()?;
        if continued && !matches!(self.peek_kind(), TokenKind::Dedent | TokenKind::Eof) {
            return self.err(
                "syntax-expected",
                format!(
                    "a resource's continued lines hold `for`, `with`, `when`, `as shape`, `else`, `transient`, or `keep`; found {}",
                    describe(self.peek_kind())
                ),
            );
        }
        if continued && matches!(self.peek_kind(), TokenKind::Dedent) {
            self.next();
        }
        let shape = shape
            .map(|(ty, _)| ty)
            .unwrap_or_else(|| TypeExpr::Named(crate::INFERRED_SHAPE.into(), span));
        Ok(ResourceDecl {
            name,
            source,
            args,
            identity,
            shape,
            placeholder,
            each,
            transient,
            keep,
            gate: gate.map(|(g, _)| g),
            span,
        })
    }

    /// Whether the next clause is `word`, on this line or on a continued
    /// one: the first continued line opens an indented block (`continued`
    /// records it), each later one is a line of that block.
    pub(super) fn clause_ahead(&mut self, word: &str, continued: &mut bool) -> bool {
        if self.at_ident(word) {
            return true;
        }
        let ahead = |n: usize| &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind;
        let is_word = |k: &TokenKind| matches!(k, TokenKind::Ident(w) if w == word);
        let opens = !*continued
            && matches!(ahead(0), TokenKind::Newline)
            && matches!(ahead(1), TokenKind::Indent)
            && is_word(ahead(2));
        let goes_on = *continued && matches!(ahead(0), TokenKind::Newline) && is_word(ahead(1));
        if opens {
            self.next();
            self.next();
            *continued = true;
        } else if goes_on {
            self.next();
        }
        opens || goes_on
    }

    pub(super) fn task(&mut self) -> R<(Task, Option<Action>)> {
        let span = self.expect_word("task")?;
        let name = self.named_ident(span)?;
        // @ref LLP 1092 D7 — `mount`, or a gate: `when cond [key=expr]`, or
        // `key=expr` alone (`when true`), spelled as `for` spells its key.
        let Some((gate, key)) = self.gate()? else {
            return self.err(
                "syntax-task-start",
                format!("`task {name}` starts at `mount`, or while a condition holds: `when cond`, `when cond key=expr` or `key=expr`"),
            );
        };
        self.newline()?;
        // Direct statement body (e.g., `task sync when online\n  send m = api()`)
        // lowers to an immediate one-shot task (`after(1, __task_NAME)`) (`LLP 1216.000` D4).
        if matches!(self.peek_kind(), TokenKind::Indent)
            && matches!(self.peek2(), TokenKind::Ident(w)
                if matches!(w.as_str(), "send" | "refresh" | "cancel"))
        {
            let body = self.required_stmt_block(span, "task", span)?;
            let synth_name = format!("__task_{name}");
            let synth = Action {
                name: synth_name.clone(),
                params: Vec::new(),
                requires: Vec::new(),
                body,
                span,
            };
            return Ok((
                Task {
                    name,
                    kind: TaskKind::After,
                    gate,
                    key,
                    timer: (Expr::Number(1.0, span), synth_name, span),
                    options: Vec::new(),
                    span,
                },
                Some(synth),
            ));
        }
        let mut timer = None;
        let mut options = Vec::new();
        let mut synth_action: Option<Action> = None;
        self.block(|p| {
            let (f, fspan) = p.ident()?;
            let mut kind = match f.as_str() {
                "every" => TaskKind::Every,
                "after" => TaskKind::After,
                "change" => TaskKind::Change,
                _ => {
                    return p.err(
                        "contract-task-body",
                        "a task body is `every(ms, action)`, `every(frame, action)`, `after(ms, action)`, `change(action)` with `key=`, or an inline block under `every`/`after`/`change`/`send`",
                    )
                }
            };
            p.expect_punct("(")?;
            // `every(frame, a)` or `every(frame)` (`LLP 1073` D1, `LLP 1216.000` D4).
            let frame = p.at_ident("frame")
                && matches!(p.peek2(), TokenKind::Punct("," | ")"));
            let ms = if kind == TaskKind::Change {
                Expr::Number(0.0, fspan)
            } else if frame {
                if kind == TaskKind::After {
                    return p.err(
                        "contract-task-body",
                        "`after` takes milliseconds; `every(frame, action)` fires each frame",
                    );
                }
                kind = TaskKind::Frame;
                let at = p.next().span;
                Expr::Number(0.0, at)
            } else {
                p.expr()?
            };
            let mut inline_body = false;
            let action = if kind == TaskKind::Change {
                if p.at_punct(")") {
                    inline_body = true;
                    format!("__task_{name}")
                } else {
                    let act = p.named_ident(fspan)?;
                    while p.eat_punct(",") {
                        let (opt, at) = p.ident()?;
                        p.expect_punct("=")?;
                        options.push((opt, p.expr()?, at));
                    }
                    act
                }
            } else if p.eat_punct(",") {
                // Either `action[, opt=val...]` or `opt=val...` followed by an inline block.
                if matches!(p.peek_kind(), TokenKind::Ident(_))
                    && matches!(p.peek2(), TokenKind::Punct("="))
                {
                    inline_body = true;
                    loop {
                        let (opt, at) = p.ident()?;
                        p.expect_punct("=")?;
                        options.push((opt, p.expr()?, at));
                        if !p.eat_punct(",") {
                            break;
                        }
                    }
                    format!("__task_{name}")
                } else {
                    let act = p.named_ident(fspan)?;
                    while p.eat_punct(",") {
                        let (opt, at) = p.ident()?;
                        p.expect_punct("=")?;
                        options.push((opt, p.expr()?, at));
                    }
                    act
                }
            } else {
                inline_body = true;
                format!("__task_{name}")
            };
            p.expect_punct(")")?;
            p.newline()?;
            if inline_body {
                let body = p.required_stmt_block(fspan, &f, span)?;
                synth_action = Some(Action {
                    name: action.clone(),
                    params: Vec::new(),
                    requires: Vec::new(),
                    body,
                    span: fspan,
                });
            }
            if timer.is_some() {
                return duplicate("task entry", &f, fspan, span);
            }
            timer = Some((kind, (ms, action, fspan)));
            Ok(())
        })?;
        let (kind, timer) = timer.ok_or(SyntaxError {
            id: "contract-task-body",
            message:
                "a task needs `every(ms, action)`, `every(frame, action)` or `after(ms, action)`"
                    .into(),
            span,
        })?;
        Ok((
            Task {
                name,
                kind,
                gate,
                key,
                timer,
                options,
                span,
            },
            synth_action,
        ))
    }
}
