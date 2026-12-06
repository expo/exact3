//! Unified brace-free `match` (`Pattern [| Pattern] [if guard] => expr | block`)
//! across expressions, action statements, and views (`LLP 1217.000` D1 §4, D5 §1).

use super::*;

#[derive(Debug, Clone)]
enum MatchPattern {
    Wildcard,
    Some(String),
    None,
    Literal(Expr),
    Variant {
        qualifier: Option<String>,
        variant: String,
        bindings: Vec<String>,
    },
}

struct ParsedArm<B> {
    patterns: Vec<MatchPattern>,
    guard: Option<Expr>,
    body: B,
    span: Span,
}

impl Parser<'_> {
    // ---- Unified brace-free `match` (`Pattern [| Pattern] [if guard] => ...`) ----

    /// Parse one pattern (`_`, `some(x)`, `none`, `[Enum.]Variant[(a, b)]`, or scalar literal).
    fn match_pattern(&mut self) -> R<MatchPattern> {
        let span = self.peek().span;
        match self.peek_kind().clone() {
            TokenKind::Ident(w) if w == "_" => {
                self.next();
                Ok(MatchPattern::Wildcard)
            }
            TokenKind::Ident(w) if w == "some" && matches!(self.peek2(), TokenKind::Punct("(")) => {
                self.next();
                self.expect_punct("(")?;
                let var = self.named_ident(span)?;
                self.expect_punct(")")?;
                Ok(MatchPattern::Some(var))
            }
            TokenKind::Ident(w) if w == "none" => {
                self.next();
                Ok(MatchPattern::None)
            }
            TokenKind::Ident(w) if w == "true" => {
                self.next();
                Ok(MatchPattern::Literal(Expr::Bool(true, span)))
            }
            TokenKind::Ident(w) if w == "false" => {
                self.next();
                Ok(MatchPattern::Literal(Expr::Bool(false, span)))
            }
            TokenKind::Str(s) => {
                self.next();
                Ok(MatchPattern::Literal(Expr::Str(s, span)))
            }
            TokenKind::Number(n) => {
                self.next();
                Ok(MatchPattern::Literal(Expr::Number(n, span)))
            }
            TokenKind::Punct("-") => {
                self.next();
                let TokenKind::Number(n) = self.peek_kind().clone() else {
                    return self.err(
                        "syntax-expected",
                        "expected a number literal after `-` in a `match` pattern",
                    );
                };
                self.next();
                Ok(MatchPattern::Literal(Expr::Number(-n, span)))
            }
            TokenKind::Ident(first) if first.starts_with(|c: char| c.is_ascii_uppercase()) => {
                self.next();
                let (qualifier, variant) = if self.eat_punct(".") {
                    let (second, _) = self.ident()?;
                    if self.eat_punct(".") {
                        let (v, _) = self.ident()?;
                        (Some(format!("{first}.{second}")), v)
                    } else {
                        (Some(first), second)
                    }
                } else {
                    (None, first)
                };
                if !variant.starts_with(|c: char| c.is_ascii_uppercase()) {
                    return Err(SyntaxError {
                        id: "syntax-enum-match",
                        message: format!(
                            "expected an enum variant starting with an uppercase letter, found `{variant}`"
                        ),
                        span,
                    });
                }
                let mut bindings = Vec::new();
                if self.eat_punct("(") {
                    while !self.at_punct(")") {
                        let (bname, bspan) = self.ident()?;
                        if bname != "_" && bindings.iter().any(|b| b == &bname) {
                            return duplicate("match binding", &bname, bspan, span);
                        }
                        bindings.push(bname);
                        if !self.eat_punct(",") {
                            break;
                        }
                    }
                    self.expect_punct(")")?;
                }
                Ok(MatchPattern::Variant {
                    qualifier,
                    variant,
                    bindings,
                })
            }
            other => self.err(
                "syntax-expected",
                format!(
                    "expected a `match` pattern (`some(x)`, `none`, `Variant(...)`, literal, or `_`), found {}",
                    describe(&other)
                ),
            ),
        }
    }

    fn parse_arm_header(&mut self) -> R<(Vec<MatchPattern>, Option<Expr>, Span)> {
        let arm_span = self.peek().span;
        let mut patterns = vec![self.match_pattern()?];
        while self.eat_punct("|") {
            let next = self.match_pattern()?;
            if matches!(
                (&patterns[0], &next),
                (MatchPattern::Variant { bindings, .. }, _) if !bindings.is_empty()
            ) || matches!(&next, MatchPattern::Variant { bindings, .. } if !bindings.is_empty())
            {
                return Err(SyntaxError {
                    id: "syntax-match-pattern",
                    message: "or-patterns (`|`) cannot bind payload variables; write separate arms"
                        .into(),
                    span: arm_span,
                });
            }
            patterns.push(next);
        }
        let guard = if self.at_ident("if") {
            self.next();
            Some(self.expr()?)
        } else {
            None
        };
        self.expect_punct("=>")?;
        Ok((patterns, guard, arm_span))
    }

    /// Parse a brace-free `match` expression (`LLP 1217.000` D1 §4).
    pub(super) fn match_expr_indented(
        &mut self,
        subject: Expr,
        below: usize,
        span: Span,
    ) -> R<Expr> {
        if self.bracket_depth > 0 {
            return Err(SyntaxError {
                id: "syntax-match-in-brackets",
                message: "indented `match` cannot appear inside `(...)`, `[...]`, or `${...}`: hoist it into a `let` binding above this expression, or use `? :` / `??` inline".into(),
                span,
            });
        }
        self.newline()?;
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return Err(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs indented `Pattern => expr` arms".into(),
                span,
            });
        }
        let mut max_depth = below;
        let arms: Vec<ParsedArm<Expr>> = self.block(|p| {
            let (patterns, guard, arm_span) = p.parse_arm_header()?;
            let body = if matches!(p.peek_kind(), TokenKind::Newline)
                && matches!(p.peek2(), TokenKind::Indent)
            {
                p.next();
                p.expr_block(arm_span)?
            } else {
                let e = p.expr()?;
                p.newline()?;
                e
            };
            max_depth = max_depth.max(p.last);
            Ok(ParsedArm {
                patterns,
                guard,
                body,
                span: arm_span,
            })
        })?;
        self.lower_match_expr(subject, arms, max_depth, span)
    }

    /// Parse an indented expression block: zero or more `let name = expr` lines
    /// followed by one final result expression (`LLP 1217.000` D1/D5).
    pub(super) fn expr_block(&mut self, owner_span: Span) -> R<Expr> {
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: "expected an indented expression block".into(),
                span: owner_span,
            });
        }
        self.next();
        let mut bindings: Vec<(String, Expr, Span, bool, Option<Box<RecordPat>>)> = Vec::new();
        let mut result: Option<Expr> = None;
        while self.block_more() {
            if result.is_some() {
                return self.err(
                    "syntax-expected-expression",
                    "an expression block holds `let name = expr` bindings followed by one result expression",
                );
            }
            if self.at_ident("let")
                && matches!(self.peek2(), TokenKind::Ident(_) | TokenKind::Punct("{"))
            {
                let lspan = self.next().span;
                let (name, pat) = if self.at_punct("{") {
                    let mut seen = Vec::new();
                    let pat = self.parse_record_pat(0, &mut seen)?;
                    (self.fresh_hygienic("d"), Some(pat))
                } else {
                    (self.ident()?.0, None)
                };
                let ty = if self.eat_punct(":") {
                    Some(self.type_expr()?)
                } else {
                    None
                };
                self.expect_punct("=")?;
                let mut value = self.expr()?;
                if let Some(ty) = ty {
                    value = Expr::Typed(Box::new(value), ty, lspan);
                }
                // A `match` expression already consumed its trailing newline/dedent.
                if !matches!(
                    self.tokens.get(self.pos.saturating_sub(1)).map(|t| &t.kind),
                    Some(TokenKind::Dedent)
                ) {
                    self.newline()?;
                }
                if let Some(pat) = pat {
                    let paths = pat.bound_paths();
                    bindings.push((name.clone(), value, lspan, false, Some(Box::new(pat))));
                    for (local, bspan, chain) in paths {
                        bindings.push((
                            local,
                            super::pat::build_member_chain(&name, &chain, bspan),
                            bspan,
                            true,
                            None,
                        ));
                    }
                } else {
                    bindings.push((name, value, lspan, true, None));
                }
            } else {
                let expr = self.expr()?;
                if !matches!(
                    self.tokens.get(self.pos.saturating_sub(1)).map(|t| &t.kind),
                    Some(TokenKind::Dedent)
                ) {
                    self.newline()?;
                }
                result = Some(expr);
            }
        }
        let mut expr = result.ok_or(SyntaxError {
            id: "syntax-expected-expression",
            message: "an expression block must end with a result expression".into(),
            span: owner_span,
        })?;
        for (name, value, lspan, authored, pat) in bindings.into_iter().rev() {
            expr = Expr::Let {
                name,
                value: Box::new(value),
                body: Box::new(expr),
                authored,
                pat,
                span: lspan,
            };
        }
        Ok(expr)
    }

    fn classify_arms<B>(&self, arms: &[ParsedArm<B>], span: Span) -> R<MatchKind> {
        if arms.is_empty() {
            return Err(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs at least one `Pattern => ...` arm".into(),
                span,
            });
        }
        let mut has_opt = false;
        let mut has_variant = false;
        let mut has_lit = false;
        for arm in arms {
            for pat in &arm.patterns {
                match pat {
                    MatchPattern::Some(..) | MatchPattern::None => has_opt = true,
                    MatchPattern::Variant { .. } => has_variant = true,
                    MatchPattern::Literal(_) => has_lit = true,
                    MatchPattern::Wildcard => {}
                }
            }
        }
        let kinds = usize::from(has_opt) + usize::from(has_variant) + usize::from(has_lit);
        if kinds > 1 {
            return Err(SyntaxError {
                id: "syntax-match-pattern",
                message: "`match` arms cannot mix option, enum variant, and literal patterns"
                    .into(),
                span,
            });
        }
        if has_opt {
            Ok(MatchKind::Option)
        } else if has_variant {
            Ok(MatchKind::Variant)
        } else {
            Ok(MatchKind::Scalar)
        }
    }

    fn lower_match_expr(
        &mut self,
        subject: Expr,
        arms: Vec<ParsedArm<Expr>>,
        below: usize,
        span: Span,
    ) -> R<Expr> {
        match self.classify_arms(&arms, span)? {
            MatchKind::Option => {
                // Fast path: unguarded `some(v) => a` and `none`/`_ => b` in any order.
                if arms.len() == 2
                    && arms
                        .iter()
                        .all(|a| a.guard.is_none() && a.patterns.len() == 1)
                {
                    let is_some_none = arms
                        .iter()
                        .any(|a| matches!(a.patterns[0], MatchPattern::Some(..)))
                        && arms.iter().any(|a| {
                            matches!(a.patterns[0], MatchPattern::None | MatchPattern::Wildcard)
                        });
                    if is_some_none {
                        let mut some = None;
                        let mut none = None;
                        for arm in arms {
                            match &arm.patterns[0] {
                                MatchPattern::Some(v) => some = Some((v.clone(), arm.body)),
                                MatchPattern::None | MatchPattern::Wildcard => {
                                    none = Some(arm.body)
                                }
                                _ => {}
                            }
                        }
                        if let (Some((var, some_e)), Some(none_e)) = (some, none) {
                            self.built(below, span)?;
                            return Ok(Expr::Match {
                                subject: Box::new(subject),
                                var,
                                some: Box::new(some_e),
                                none: Box::new(none_e),
                                span,
                            });
                        }
                        unreachable!()
                    }
                }
                // General option match (with guards or repeated `some(v) if ...` arms):
                let mut fallback: Option<Expr> = None;
                let mut some_arms: Vec<(String, Option<Expr>, Expr, Span)> = Vec::new();
                for arm in arms {
                    let is_catch_all = arm.guard.is_none()
                        && arm
                            .patterns
                            .iter()
                            .any(|p| matches!(p, MatchPattern::None | MatchPattern::Wildcard));
                    if is_catch_all {
                        fallback = Some(arm.body);
                        continue;
                    }
                    if let Some(MatchPattern::Some(v)) = arm.patterns.first() {
                        some_arms.push((v.clone(), arm.guard, arm.body, arm.span));
                    }
                }
                let none_e = fallback.ok_or(SyntaxError {
                    id: "contract-match-arms",
                    message: "option `match` needs a `none => ...` or `_ => ...` arm".into(),
                    span,
                })?;
                let tmp = self.fresh("optm");
                let mut some_chain = none_e.clone();
                for (var, guard, body, aspan) in some_arms.into_iter().rev() {
                    let bound_body = Expr::Let {
                        name: var.clone(),
                        value: Box::new(Expr::Ident(tmp.clone(), aspan)),
                        body: Box::new(body),
                        authored: false,
                        pat: None,
                        span: aspan,
                    };
                    some_chain = match guard {
                        Some(g) => {
                            let cond = Expr::Let {
                                name: var,
                                value: Box::new(Expr::Ident(tmp.clone(), aspan)),
                                body: Box::new(g),
                                authored: false,
                                pat: None,
                                span: aspan,
                            };
                            Expr::Ternary(
                                Box::new(cond),
                                Box::new(bound_body),
                                Box::new(some_chain),
                                aspan,
                            )
                        }
                        None => bound_body,
                    };
                }
                self.built(below, span)?;
                Ok(Expr::Match {
                    subject: Box::new(subject),
                    var: tmp,
                    some: Box::new(some_chain),
                    none: Box::new(none_e),
                    span,
                })
            }
            MatchKind::Variant => {
                let mut enum_arms = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut iter = arm.patterns.into_iter();
                    let first = iter.next().unwrap();
                    match first {
                        MatchPattern::Wildcard => {
                            enum_arms.push(EnumMatchArm {
                                qualifier: None,
                                variant: "_".into(),
                                or_variants: Vec::new(),
                                wildcard: true,
                                guard: arm.guard,
                                bindings: Vec::new(),
                                body: arm.body,
                                span: arm.span,
                            });
                        }
                        MatchPattern::Variant {
                            qualifier,
                            variant,
                            bindings,
                            ..
                        } => {
                            let mut or_variants = Vec::new();
                            for alt in iter {
                                if let MatchPattern::Variant {
                                    qualifier: q,
                                    variant: v,
                                    ..
                                } = alt
                                {
                                    or_variants.push((q, v));
                                }
                            }
                            enum_arms.push(EnumMatchArm {
                                qualifier,
                                variant,
                                or_variants,
                                wildcard: false,
                                guard: arm.guard,
                                bindings,
                                body: arm.body,
                                span: arm.span,
                            });
                        }
                        _ => unreachable!(),
                    }
                }
                self.built(below, span)?;
                Ok(Expr::EnumMatch {
                    subject: Box::new(subject),
                    arms: enum_arms,
                    span,
                })
            }
            MatchKind::Scalar => {
                let subj_var = self.fresh("m");
                let (exhaustive_bool, has_wildcard) = check_scalar_exhaustiveness(&arms, span)?;
                if !has_wildcard && !exhaustive_bool {
                    return Err(SyntaxError {
                        id: "contract-match-exhaustive",
                        message: "scalar `match` must end with a `_ => ...` fallback arm".into(),
                        span,
                    });
                }
                let mut iter = arms.into_iter().rev();
                let last = iter.next().unwrap();
                let mut acc = last.body;
                for arm in iter {
                    let cond = scalar_arm_condition(&subj_var, &arm.patterns, arm.guard, arm.span);
                    acc =
                        Expr::Ternary(Box::new(cond), Box::new(arm.body), Box::new(acc), arm.span);
                }
                self.built(below, span)?;
                Ok(Expr::Let {
                    name: subj_var,
                    value: Box::new(subject),
                    body: Box::new(acc),
                    authored: false,
                    pat: None,
                    span,
                })
            }
        }
    }

    /// Parse unified brace-free `match` inside an action statement block.
    pub(super) fn match_stmt_indented(
        &mut self,
        subject: Expr,
        span: Span,
        action: Span,
    ) -> R<Vec<Stmt>> {
        let arms: Vec<ParsedArm<Vec<Stmt>>> = self.block(|p| {
            let (patterns, guard, arm_span) = p.parse_arm_header()?;
            let body = if matches!(p.peek_kind(), TokenKind::Newline)
                && matches!(p.peek2(), TokenKind::Indent)
            {
                p.next();
                p.stmt_block(action)?
            } else {
                let mut single = Vec::new();
                p.stmt_into(action, &mut single)?;
                single
            };
            Ok(ParsedArm {
                patterns,
                guard,
                body,
                span: arm_span,
            })
        })?;
        match self.classify_arms(&arms, span)? {
            MatchKind::Option => {
                let mut some = None;
                let mut none = None;
                for arm in arms {
                    match arm.patterns.first() {
                        Some(MatchPattern::Some(v)) => {
                            let body = match arm.guard {
                                Some(g) => vec![Stmt::If {
                                    cond: g,
                                    then: arm.body,
                                    otherwise: Vec::new(),
                                    span: arm.span,
                                }],
                                None => arm.body,
                            };
                            some = Some((v.clone(), body));
                        }
                        Some(MatchPattern::None | MatchPattern::Wildcard) => {
                            none = Some(arm.body);
                        }
                        _ => {}
                    }
                }
                let some = some.ok_or(SyntaxError {
                    id: "contract-match-arms",
                    message: "option `match` needs a `some(x) => ...` arm".into(),
                    span,
                })?;
                let none = none.unwrap_or_default();
                Ok(vec![Stmt::Match {
                    subject,
                    some,
                    none,
                    span,
                }])
            }
            MatchKind::Scalar => {
                let subj_var = self.fresh("m");
                let mut chain: Vec<Stmt> = Vec::new();
                for arm in arms.into_iter().rev() {
                    let is_wild = arm.guard.is_none()
                        && arm
                            .patterns
                            .iter()
                            .any(|p| matches!(p, MatchPattern::Wildcard));
                    if is_wild {
                        chain = arm.body;
                    } else {
                        let cond =
                            scalar_arm_condition(&subj_var, &arm.patterns, arm.guard, arm.span);
                        chain = vec![Stmt::If {
                            cond,
                            then: arm.body,
                            otherwise: chain,
                            span: arm.span,
                        }];
                    }
                }
                let mut out = vec![Stmt::Let {
                    name: subj_var,
                    expr: subject,
                    pat: None,
                    span,
                }];
                out.extend(chain);
                Ok(out)
            }
            MatchKind::Variant => {
                let subj_var = self.fresh("em");
                // Exhaustiveness witness checked by `tagged_enums::infer_match`.
                let witness_arms: Vec<EnumMatchArm> = arms
                    .iter()
                    .map(|arm| arm_to_bool_witness(arm, true))
                    .collect();
                let witness = Stmt::Let {
                    name: self.fresh("exh"),
                    expr: Expr::EnumMatch {
                        subject: Box::new(Expr::Ident(subj_var.clone(), span)),
                        arms: witness_arms,
                        span,
                    },
                    pat: None,
                    span,
                };
                let mut chain: Vec<Stmt> = Vec::new();
                for arm in arms.into_iter().rev() {
                    let is_wild = arm.guard.is_none()
                        && arm
                            .patterns
                            .iter()
                            .any(|p| matches!(p, MatchPattern::Wildcard));
                    if is_wild {
                        chain = arm.body;
                        continue;
                    }
                    let tag_cond = enum_arm_test(&subj_var, &arm);
                    let mut inner = match arm.guard {
                        Some(g) => vec![Stmt::If {
                            cond: g,
                            then: arm.body,
                            otherwise: chain.clone(),
                            span: arm.span,
                        }],
                        None => arm.body,
                    };
                    if let Some(MatchPattern::Variant {
                        qualifier,
                        variant,
                        bindings,
                        ..
                    }) = arm.patterns.first()
                    {
                        for (idx, bname) in bindings.iter().enumerate().rev() {
                            if bname == "_" {
                                continue;
                            }
                            let extract = enum_field_extract(
                                &subj_var,
                                qualifier.clone(),
                                variant.clone(),
                                bindings.len(),
                                idx,
                                arm.span,
                            );
                            inner = vec![Stmt::Match {
                                subject: extract,
                                some: (bname.clone(), inner),
                                none: Vec::new(),
                                span: arm.span,
                            }];
                        }
                    }
                    chain = vec![Stmt::If {
                        cond: tag_cond,
                        then: inner,
                        otherwise: chain,
                        span: arm.span,
                    }];
                }
                let mut out = vec![
                    Stmt::Let {
                        name: subj_var,
                        expr: subject,
                        pat: None,
                        span,
                    },
                    witness,
                ];
                out.extend(chain);
                Ok(out)
            }
        }
    }

    /// Parse unified brace-free `match` inside a view block.
    pub(super) fn match_view_indented(
        &mut self,
        subject: Expr,
        span: Span,
        out: &mut Vec<Node>,
    ) -> R<()> {
        let arms: Vec<ParsedArm<Vec<Node>>> = self.block(|p| {
            let (patterns, guard, arm_span) = p.parse_arm_header()?;
            let body = if matches!(p.peek_kind(), TokenKind::Newline)
                && matches!(p.peek2(), TokenKind::Indent)
            {
                p.next();
                p.view_block_allow_empty(arm_span, "match arm")?
            } else if p.at_ident("empty")
                && matches!(
                    p.peek2(),
                    TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
                )
            {
                p.next();
                p.newline()?;
                Vec::new()
            } else {
                let mut single = Vec::new();
                p.node(&mut single)?;
                single
            };
            Ok(ParsedArm {
                patterns,
                guard,
                body,
                span: arm_span,
            })
        })?;
        match self.classify_arms(&arms, span)? {
            MatchKind::Option => {
                let mut some = None;
                let mut none = None;
                for arm in arms {
                    match arm.patterns.first() {
                        Some(MatchPattern::Some(v)) => {
                            let body = match arm.guard {
                                Some(g) => vec![Node::When {
                                    tag: 0,
                                    cond: g,
                                    then: arm.body,
                                    otherwise: Vec::new(),
                                    span: arm.span,
                                }],
                                None => arm.body,
                            };
                            some = Some((v.clone(), body));
                        }
                        Some(MatchPattern::None | MatchPattern::Wildcard) => {
                            none = Some(arm.body);
                        }
                        _ => {}
                    }
                }
                let some = some.ok_or(SyntaxError {
                    id: "contract-match-arms",
                    message: "option `match` needs a `some(x) => ...` arm".into(),
                    span,
                })?;
                let none = none.unwrap_or_default();
                self.record_extent(span);
                out.push(Node::Match {
                    tag: 0,
                    subject,
                    some,
                    none,
                    pat: None,
                    span,
                });
                Ok(())
            }
            MatchKind::Scalar => {
                let mut chain: Vec<Node> = Vec::new();
                for arm in arms.into_iter().rev() {
                    let is_wild = arm.guard.is_none()
                        && arm
                            .patterns
                            .iter()
                            .any(|p| matches!(p, MatchPattern::Wildcard));
                    if is_wild {
                        chain = arm.body;
                    } else {
                        let cond =
                            scalar_arm_condition_expr(&subject, &arm.patterns, arm.guard, arm.span);
                        chain = vec![Node::When {
                            tag: 0,
                            cond,
                            then: arm.body,
                            otherwise: chain,
                            span: arm.span,
                        }];
                    }
                }
                self.record_extent(span);
                out.extend(chain);
                Ok(())
            }
            MatchKind::Variant => {
                let mut chain: Vec<Node> = Vec::new();
                for arm in arms.into_iter().rev() {
                    let is_wild = arm.guard.is_none()
                        && arm
                            .patterns
                            .iter()
                            .any(|p| matches!(p, MatchPattern::Wildcard));
                    if is_wild {
                        chain = arm.body;
                        continue;
                    }
                    let tag_cond = enum_arm_test_expr(&subject, &arm);
                    let mut inner = match arm.guard {
                        Some(g) => vec![Node::When {
                            tag: 0,
                            cond: g,
                            then: arm.body,
                            otherwise: chain.clone(),
                            span: arm.span,
                        }],
                        None => arm.body,
                    };
                    if let Some(MatchPattern::Variant {
                        qualifier,
                        variant,
                        bindings,
                        ..
                    }) = arm.patterns.first()
                    {
                        for (idx, bname) in bindings.iter().enumerate().rev() {
                            if bname == "_" {
                                continue;
                            }
                            let extract = enum_field_extract_expr(
                                &subject,
                                qualifier.clone(),
                                variant.clone(),
                                bindings.len(),
                                idx,
                                arm.span,
                            );
                            inner = vec![Node::Match {
                                tag: 0,
                                subject: extract,
                                some: (bname.clone(), inner),
                                none: Vec::new(),
                                pat: None,
                                span: arm.span,
                            }];
                        }
                    }
                    chain = vec![Node::When {
                        tag: 0,
                        cond: tag_cond,
                        then: inner,
                        otherwise: chain,
                        span: arm.span,
                    }];
                }
                self.record_extent(span);
                out.extend(chain);
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    Option,
    Variant,
    Scalar,
}

fn check_scalar_exhaustiveness<B>(arms: &[ParsedArm<B>], span: Span) -> R<(bool, bool)> {
    let mut saw_true = false;
    let mut saw_false = false;
    let mut saw_wildcard = false;
    for (idx, arm) in arms.iter().enumerate() {
        if saw_wildcard {
            return Err(SyntaxError {
                id: "contract-match-unreachable",
                message: "unreachable `match` arm after `_`".into(),
                span: arm.span,
            });
        }
        if arm.guard.is_none() {
            for pat in &arm.patterns {
                match pat {
                    MatchPattern::Wildcard => {
                        if idx + 1 < arms.len() {
                            // Reported on the next iteration as unreachable.
                        }
                        saw_wildcard = true;
                    }
                    MatchPattern::Literal(Expr::Bool(true, _)) => saw_true = true,
                    MatchPattern::Literal(Expr::Bool(false, _)) => saw_false = true,
                    _ => {}
                }
            }
        }
    }
    let _ = span;
    Ok((saw_true && saw_false, saw_wildcard))
}

fn scalar_arm_condition(
    subj_var: &str,
    patterns: &[MatchPattern],
    guard: Option<Expr>,
    span: Span,
) -> Expr {
    scalar_arm_condition_expr(
        &Expr::Ident(subj_var.to_string(), span),
        patterns,
        guard,
        span,
    )
}

fn scalar_arm_condition_expr(
    subj: &Expr,
    patterns: &[MatchPattern],
    guard: Option<Expr>,
    span: Span,
) -> Expr {
    let mut pat_cond: Option<Expr> = None;
    for pat in patterns {
        let eq = match pat {
            MatchPattern::Literal(lit) => Expr::Binary(
                BinOp::Eq,
                Box::new(subj.clone()),
                Box::new(lit.clone()),
                span,
            ),
            MatchPattern::Wildcard => Expr::Bool(true, span),
            _ => Expr::Bool(false, span),
        };
        pat_cond = Some(match pat_cond {
            None => eq,
            Some(prev) => Expr::Binary(BinOp::Or, Box::new(prev), Box::new(eq), span),
        });
    }
    let base = pat_cond.unwrap_or(Expr::Bool(true, span));
    match guard {
        Some(g) => Expr::Binary(BinOp::And, Box::new(base), Box::new(g), span),
        None => base,
    }
}

fn arm_to_bool_witness<B>(arm: &ParsedArm<B>, value: bool) -> EnumMatchArm {
    let mut iter = arm.patterns.iter();
    match iter.next().unwrap() {
        MatchPattern::Wildcard => EnumMatchArm {
            qualifier: None,
            variant: "_".into(),
            or_variants: Vec::new(),
            wildcard: true,
            guard: None,
            bindings: Vec::new(),
            body: Expr::Bool(value, arm.span),
            span: arm.span,
        },
        MatchPattern::Variant {
            qualifier,
            variant,
            bindings,
            ..
        } => {
            let mut or_variants = Vec::new();
            for alt in iter {
                if let MatchPattern::Variant {
                    qualifier: q,
                    variant: v,
                    ..
                } = alt
                {
                    or_variants.push((q.clone(), v.clone()));
                }
            }
            EnumMatchArm {
                qualifier: qualifier.clone(),
                variant: variant.clone(),
                or_variants,
                wildcard: false,
                guard: None,
                bindings: vec!["_".into(); bindings.len()],
                body: Expr::Bool(value, arm.span),
                span: arm.span,
            }
        }
        _ => EnumMatchArm {
            qualifier: None,
            variant: "_".into(),
            or_variants: Vec::new(),
            wildcard: true,
            guard: None,
            bindings: Vec::new(),
            body: Expr::Bool(value, arm.span),
            span: arm.span,
        },
    }
}

fn enum_arm_test<B>(subj_var: &str, arm: &ParsedArm<B>) -> Expr {
    enum_arm_test_expr(&Expr::Ident(subj_var.to_string(), arm.span), arm)
}

fn enum_arm_test_expr<B>(subj: &Expr, arm: &ParsedArm<B>) -> Expr {
    let hit = arm_to_bool_witness(arm, true);
    let miss = EnumMatchArm {
        qualifier: None,
        variant: "_".into(),
        or_variants: Vec::new(),
        wildcard: true,
        guard: None,
        bindings: Vec::new(),
        body: Expr::Bool(false, arm.span),
        span: arm.span,
    };
    Expr::EnumMatch {
        subject: Box::new(subj.clone()),
        arms: vec![hit, miss],
        span: arm.span,
    }
}

fn enum_field_extract(
    subj_var: &str,
    qualifier: Option<String>,
    variant: String,
    arity: usize,
    index: usize,
    span: Span,
) -> Expr {
    enum_field_extract_expr(
        &Expr::Ident(subj_var.to_string(), span),
        qualifier,
        variant,
        arity,
        index,
        span,
    )
}

fn enum_field_extract_expr(
    subj: &Expr,
    qualifier: Option<String>,
    variant: String,
    arity: usize,
    index: usize,
    span: Span,
) -> Expr {
    let mut bindings = vec!["_".to_string(); arity];
    let target_name = format!("__f{index}");
    bindings[index] = target_name.clone();
    Expr::EnumMatch {
        subject: Box::new(subj.clone()),
        arms: vec![
            EnumMatchArm {
                qualifier,
                variant,
                or_variants: Vec::new(),
                wildcard: false,
                guard: None,
                bindings,
                body: Expr::Some(Box::new(Expr::Ident(target_name, span)), span),
                span,
            },
            EnumMatchArm {
                qualifier: None,
                variant: "_".into(),
                or_variants: Vec::new(),
                wildcard: true,
                guard: None,
                bindings: Vec::new(),
                body: Expr::None(span),
                span,
            },
        ],
        span,
    }
}
