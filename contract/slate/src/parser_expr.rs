//! Contract Slate v1 expression and pattern parser
//! (`LLP 1225.000` D1, `LLP 1229.001` D1, `LLP 1229.005` D3–D4, `LLP 1231.000` D2–D3).

use crate::cst::*;
use crate::parser::{ExprMode, Parser};
use crate::props_table::is_valid_hex_color;
use contract_hir_api::Span;

impl Parser<'_> {
    pub(crate) fn parse_expr(&mut self) -> Expr {
        self.parse_expr_in(ExprMode::General)
    }

    pub(crate) fn parse_expr_in(&mut self, mode: ExprMode) -> Expr {
        // Expression `match expr:` with single-line `pat: expr` or indented `pat:\n  expr` arms.
        if self.peek().kind == TokenKind::Ident && self.peek().text == "match" {
            return self.parse_match_expr(mode);
        }
        // Single-param lambda `x => expr`
        if self.peek().kind == TokenKind::Ident && self.peek_at(1).kind == TokenKind::FatArrow {
            let ptok = self.bump();
            self.bump(); // `=>`
            let body = self.parse_expr_in(mode);
            let span = Span::new(self.module, ptok.span.start, body.span().end);
            return Expr::Lambda {
                params: vec![ptok.text],
                body: Box::new(body),
                span,
            };
        }
        // Multi-param lambda `(a, b) => expr` or `() => expr`
        if self.peek().kind == TokenKind::LParen && self.looks_like_lambda_params() {
            let start = self.bump().span; // `(`
            let mut params = Vec::new();
            while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                params.push(self.expect_ident("lambda parameter"));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`");
            self.expect(TokenKind::FatArrow, "`=>`");
            let body = self.parse_expr_in(mode);
            let span = Span::new(self.module, start.start, body.span().end);
            return Expr::Lambda {
                params,
                body: Box::new(body),
                span,
            };
        }

        let cond = self.parse_coalesce(mode);
        if self.peek().kind == TokenKind::Question {
            let q = self.bump();
            self.ternary_questions.insert(q.span.start);
            let yes = self.parse_expr_in(mode);
            if let Some(colon) = self.expect(TokenKind::Colon, "`:` in ternary expression") {
                self.ternary_colons.insert(colon.span.start);
            }
            let no = self.parse_expr_in(mode);
            let span = Span::new(self.module, cond.span().start, no.span().end);
            Expr::Ternary {
                cond: Box::new(cond),
                yes: Box::new(yes),
                no: Box::new(no),
                span,
            }
        } else {
            cond
        }
    }

    fn looks_like_lambda_params(&self) -> bool {
        let mut idx = 1usize; // after `(`
        if self.peek_at(idx).kind == TokenKind::RParen {
            return self.peek_at(idx + 1).kind == TokenKind::FatArrow;
        }
        loop {
            if self.peek_at(idx).kind != TokenKind::Ident {
                return false;
            }
            idx += 1;
            match self.peek_at(idx).kind {
                TokenKind::Comma => idx += 1,
                TokenKind::RParen => return self.peek_at(idx + 1).kind == TokenKind::FatArrow,
                _ => return false,
            }
        }
    }

    fn parse_match_expr(&mut self, mode: ExprMode) -> Expr {
        let start = self.bump().span; // `match`
        let subject = self.parse_expr();
        self.expect(TokenKind::Colon, "`:`");
        let mut arms = Vec::new();
        if self.expect_indented_block_start("match expression arms") {
            while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                self.skip_newlines();
                if self.peek().kind == TokenKind::Dedent {
                    break;
                }
                let before = self.pos;
                let pat = self.parse_match_pattern();
                self.expect(TokenKind::Colon, "`:`");
                // Single-line `match` expression arms (`LLP 1229.001` D1.2) OR indented expression!
                let body = if self.peek().kind == TokenKind::Newline {
                    self.skip_newlines();
                    if self.eat(TokenKind::Indent) {
                        let e = self.parse_expr_in(mode);
                        self.skip_newlines();
                        self.eat(TokenKind::Dedent);
                        e
                    } else {
                        Expr::Null(self.peek().span)
                    }
                } else {
                    let e = self.parse_expr_in(mode);
                    self.skip_newlines();
                    e
                };
                arms.push((pat, body));
                if self.pos == before {
                    self.bump();
                }
            }
            self.eat(TokenKind::Dedent);
        }
        let end = arms
            .last()
            .map(|(_, e)| e.span().end)
            .unwrap_or(subject.span().end);
        Expr::Match {
            subject: Box::new(subject),
            arms,
            span: Span::new(self.module, start.start, end),
        }
    }

    pub(crate) fn parse_match_pattern(&mut self) -> MatchPattern {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Str => {
                self.bump();
                if self.peek().kind == TokenKind::Pipe {
                    let mut lits = vec![tok.text];
                    while self.eat(TokenKind::Pipe) {
                        let s = self
                            .expect(TokenKind::Str, "string literal pattern")
                            .map(|t| t.text)
                            .unwrap_or_default();
                        lits.push(s);
                    }
                    MatchPattern::StrOr(lits, tok.span)
                } else {
                    MatchPattern::Str(tok.text, tok.span)
                }
            }
            TokenKind::Int => {
                self.bump();
                MatchPattern::Int(self.parse_safe_int(&tok.text, tok.span), tok.span)
            }
            TokenKind::Ident => {
                self.bump();
                match tok.text.as_str() {
                    "_" => MatchPattern::Wildcard(tok.span),
                    "true" => MatchPattern::Bool(true, tok.span),
                    "false" => MatchPattern::Bool(false, tok.span),
                    "null" => MatchPattern::Null(tok.span),
                    "ok" | "err" | "fresh" | "failed" | "pending" | "refreshing" | "stale"
                    | "idle" => {
                        let mut binders = Vec::new();
                        if self.peek().kind == TokenKind::Ident {
                            binders.push(self.bump().text);
                            while self.eat(TokenKind::Comma) {
                                binders.push(self.expect_ident("pattern binder"));
                            }
                        }
                        MatchPattern::Outcome {
                            tag: tok.text,
                            binders,
                            span: tok.span,
                        }
                    }
                    other if other.chars().next().is_some_and(|c| c.is_ascii_uppercase()) => {
                        let (qualifier, vname) = if self.eat(TokenKind::Dot) {
                            (Some(tok.text), self.expect_ident("variant name"))
                        } else {
                            (None, tok.text)
                        };
                        let mut args = Vec::new();
                        if self.eat(TokenKind::LParen) {
                            while self.peek().kind != TokenKind::RParen
                                && self.peek().kind != TokenKind::Eof
                            {
                                args.push(self.parse_match_pattern());
                                if !self.eat(TokenKind::Comma) {
                                    break;
                                }
                            }
                            self.expect(TokenKind::RParen, "`)`");
                        }
                        MatchPattern::Variant {
                            qualifier,
                            name: vname,
                            args,
                            span: tok.span,
                        }
                    }
                    _ => MatchPattern::Ident(tok.text, tok.span),
                }
            }
            _ => {
                self.bump();
                self.diags.push(SlateDiag::new(
                    "S007",
                    format!("expected match pattern, found `{}`", tok.text),
                    tok.span,
                ));
                MatchPattern::Wildcard(tok.span)
            }
        }
    }

    fn parse_coalesce(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_or(mode);
        while self.eat(TokenKind::QuestionQuestion) {
            let rhs = self.parse_or(mode);
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Coalesce {
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_or(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_and(mode);
        loop {
            if self.eat(TokenKind::PipePipe) {
                let rhs = self.parse_and(mode);
                let span = Span::new(self.module, lhs.span().start, rhs.span().end);
                lhs = Expr::Binary {
                    op: BinOp::Or,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                    span,
                };
            } else if self.peek().kind == TokenKind::Ident && self.peek().text == "or" {
                let tok = self.bump();
                self.diags.push(
                    SlateDiag::new(
                        "S007",
                        "logical OR in Contract Slate uses `||`, not `or`",
                        tok.span,
                    )
                    .with_fix("replace `or` with `||`")
                    .with_machine_fix(
                        "Replace `or` with `||`",
                        tok.span.start,
                        tok.span.end,
                        "||",
                    ),
                );
                let rhs = self.parse_and(mode);
                let span = Span::new(self.module, lhs.span().start, rhs.span().end);
                lhs = Expr::Binary {
                    op: BinOp::Or,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                    span,
                };
            } else {
                break;
            }
        }
        lhs
    }

    fn parse_and(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_cmp(mode);
        loop {
            if self.eat(TokenKind::AmpAmp) {
                let rhs = self.parse_cmp(mode);
                let span = Span::new(self.module, lhs.span().start, rhs.span().end);
                lhs = Expr::Binary {
                    op: BinOp::And,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                    span,
                };
            } else if self.peek().kind == TokenKind::Ident && self.peek().text == "and" {
                let tok = self.bump();
                self.diags.push(
                    SlateDiag::new(
                        "S007",
                        "logical AND in Contract Slate uses `&&`, not `and`",
                        tok.span,
                    )
                    .with_fix("replace `and` with `&&`")
                    .with_machine_fix(
                        "Replace `and` with `&&`",
                        tok.span.start,
                        tok.span.end,
                        "&&",
                    ),
                );
                let rhs = self.parse_cmp(mode);
                let span = Span::new(self.module, lhs.span().start, rhs.span().end);
                lhs = Expr::Binary {
                    op: BinOp::And,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                    span,
                };
            } else {
                break;
            }
        }
        lhs
    }

    fn parse_cmp(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_add(mode);
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add(mode);
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Binary {
                op,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_add(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_mul(mode);
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul(mode);
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Binary {
                op,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_mul(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_unary(mode);
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Rem,
                TokenKind::Ident if self.peek().text == "div" => BinOp::Div,
                TokenKind::Ident if self.peek().text == "rem" => BinOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary(mode);
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Binary {
                op,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_unary(&mut self, mode: ExprMode) -> Expr {
        let span = self.peek().span;
        if self.eat(TokenKind::Minus) {
            let e = self.parse_unary(mode);
            let s = Span::new(self.module, span.start, e.span().end);
            return Expr::Unary {
                op: UnOp::Neg,
                expr: Box::new(e),
                span: s,
            };
        }
        if self.eat(TokenKind::Bang) {
            let e = self.parse_unary(mode);
            let s = Span::new(self.module, span.start, e.span().end);
            return Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(e),
                span: s,
            };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "not"
            && !matches!(
                self.peek_at(1).kind,
                TokenKind::Newline
                    | TokenKind::Dedent
                    | TokenKind::Eof
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::RBrace
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Eq
                    | TokenKind::Dot
            )
        {
            let not_tok = self.bump();
            let next_start = self.peek().span.start;
            self.diags.push(
                SlateDiag::new(
                    "S007",
                    "logical NOT in Contract Slate uses `!`, not `not`",
                    not_tok.span,
                )
                .with_fix("replace `not ` with `!`")
                .with_machine_fix(
                    "Replace `not` with `!`",
                    not_tok.span.start,
                    next_start,
                    "!",
                ),
            );
            let e = self.parse_unary(mode);
            let s = Span::new(self.module, not_tok.span.start, e.span().end);
            return Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(e),
                span: s,
            };
        }
        self.parse_postfix(mode)
    }

    fn parse_postfix(&mut self, mode: ExprMode) -> Expr {
        let mut expr = self.parse_primary(mode);
        loop {
            if self.eat(TokenKind::Dot) {
                let field_tok = self.peek().clone();
                let field = self.expect_ident("field name");
                let span = Span::new(
                    self.module,
                    expr.span().start,
                    field_tok.span.end.max(expr.span().end),
                );
                expr = Expr::Field {
                    base: Box::new(expr),
                    field,
                    optional: false,
                    span,
                };
            } else if self.eat(TokenKind::QuestionDot) {
                let field_tok = self.peek().clone();
                let field = self.expect_ident("optional field name");
                let span = Span::new(
                    self.module,
                    expr.span().start,
                    field_tok.span.end.max(expr.span().end),
                );
                expr = Expr::Field {
                    base: Box::new(expr),
                    field,
                    optional: true,
                    span,
                };
            } else if matches!(&expr, Expr::Ident(name, _) if name == "parseId")
                && self.peek().kind == TokenKind::Lt
            {
                let start = expr.span().start;
                self.bump(); // `<`
                let brand = self.expect_ident("ID entity brand");
                let carrier = if self.eat(TokenKind::Comma) {
                    self.expect_ident("ID carrier (`string` or `int`)")
                } else {
                    "string".into()
                };
                self.expect(TokenKind::Gt, "`>`");
                let args = self.parse_call_args();
                let end = self.peek().span.start;
                let span = Span::new(self.module, start, end);
                expr = Expr::Call {
                    callee: Box::new(Expr::Ident(
                        format!("parseId<{brand},{carrier}>"),
                        expr.span(),
                    )),
                    args,
                    span,
                };
            } else if self.eat(TokenKind::LBracket) {
                let index = self.parse_expr();
                let end = self
                    .expect(TokenKind::RBracket, "`]`")
                    .map(|t| t.span.end)
                    .unwrap_or(index.span().end);
                let span = Span::new(self.module, expr.span().start, end);
                expr = Expr::Index {
                    base: Box::new(expr),
                    index: Box::new(index),
                    span,
                };
            } else if self.peek().kind == TokenKind::LParen && !self.peek().spaced {
                let args = self.parse_call_args();
                let span = Span::new(self.module, expr.span().start, self.peek().span.start);
                expr = Expr::Call {
                    callee: Box::new(expr),
                    args,
                    span,
                };
            } else if self.peek().kind == TokenKind::Ident
                && self.peek().text == "with"
                && self.peek_at(1).kind == TokenKind::LBrace
            {
                self.bump(); // `with`
                let (fields, end) = self.parse_brace_record_fields();
                let span = Span::new(self.module, expr.span().start, end);
                expr = Expr::With {
                    base: Box::new(expr),
                    fields,
                    span,
                };
            } else {
                break;
            }
        }
        expr
    }

    fn parse_brace_record_fields(&mut self) -> (Vec<(String, Expr)>, u32) {
        let lbrace = self.bump(); // `{`
        let mut fields = Vec::new();
        while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
            let before = self.pos;
            let k = self.expect_ident("record field name");
            if self.peek().kind == TokenKind::Eq {
                let eq = self.bump();
                self.diags.push(
                    SlateDiag::new(
                        "S010",
                        "brace record literal fields use `:`, not `=`",
                        eq.span,
                    )
                    .with_fix("replace `=` with `:`")
                    .with_machine_fix(
                        "Replace `=` with `:` in record literal",
                        eq.span.start,
                        eq.span.end,
                        ":",
                    ),
                );
            } else {
                self.expect(TokenKind::Colon, "`:` in record literal");
            }
            let v = self.parse_expr();
            fields.push((k, v));
            self.eat(TokenKind::Comma);
            if self.pos == before {
                self.bump();
            }
        }
        let end = self
            .expect(TokenKind::RBrace, "`}`")
            .map(|t| t.span.end)
            .unwrap_or(lbrace.span.end);
        (fields, end)
    }

    fn parse_safe_int(&mut self, text: &str, span: Span) -> i64 {
        const MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
        match text.parse::<i64>() {
            Ok(v) if v <= MAX_SAFE_INT => v,
            _ => {
                self.diags.push(SlateDiag::new(
                    "S004",
                    format!(
                        "integer literal `{text}` exceeds safe 53-bit integer range (±{MAX_SAFE_INT})"
                    ),
                    span,
                ));
                0
            }
        }
    }

    pub(crate) fn parse_primary(&mut self, mode: ExprMode) -> Expr {
        let tok = self.bump();
        match tok.kind {
            TokenKind::Int => Expr::Int(self.parse_safe_int(&tok.text, tok.span), tok.span),
            TokenKind::Float => Expr::Float(tok.text.parse().unwrap_or(0.0), tok.span),
            TokenKind::UnitLit => Expr::UnitLit(tok.text, tok.span),
            TokenKind::Str => self.split_interpolation(tok.text, tok.span),
            TokenKind::HashWord => match mode {
                ExprMode::StyleValue => {
                    if !is_valid_hex_color(&tok.text) {
                        self.diags.push(
                            SlateDiag::new(
                                "S013",
                                format!(
                                    "invalid hex color `#{}` in style value (expected 3, 4, 6, or 8 hex digits)",
                                    tok.text
                                ),
                                tok.span,
                            )
                            .with_fix("use a valid hex color like `#2563eb` or a named token"),
                        );
                    }
                    Expr::HexColor(format!("#{}", tok.text), tok.span)
                }
                ExprMode::AnchorProp => Expr::Anchor(tok.text, tok.span),
                ExprMode::General => {
                    self.diags.push(
                        SlateDiag::new(
                            "S013",
                            format!(
                                "raw `#{}` is not valid in general expressions; use `Color(\"#{}\")` for colors or place `#id` in an anchor position",
                                tok.text, tok.text
                            ),
                            tok.span,
                        )
                        .with_fix(format!("replace `#{}` with `Color(\"#{}\")`", tok.text, tok.text)),
                    );
                    Expr::HexColor(format!("#{}", tok.text), tok.span)
                }
            },
            TokenKind::Question => Expr::Hole(tok.span),
            TokenKind::Ident => match tok.text.as_str() {
                "true" => Expr::Bool(true, tok.span),
                "false" => Expr::Bool(false, tok.span),
                "null" => Expr::Null(tok.span),
                "undefined" | "None" => {
                    self.diags.push(
                        SlateDiag::new(
                            "S007",
                            format!("`{}` is not valid in Contract Slate; use `null`", tok.text),
                            tok.span,
                        )
                        .with_fix("replace with `null`")
                        .with_machine_fix(
                            format!("Replace `{}` with `null`", tok.text),
                            tok.span.start,
                            tok.span.end,
                            "null",
                        ),
                    );
                    Expr::Null(tok.span)
                }
                "True" | "False" => {
                    let rep = if tok.text == "True" { "true" } else { "false" };
                    self.diags.push(
                        SlateDiag::new(
                            "S007",
                            format!("`{}` is not valid in Contract Slate; use `{rep}`", tok.text),
                            tok.span,
                        )
                        .with_fix(format!("replace `{}` with `{rep}`", tok.text))
                        .with_machine_fix(
                            format!("Replace `{}` with `{rep}`", tok.text),
                            tok.span.start,
                            tok.span.end,
                            rep,
                        ),
                    );
                    Expr::Bool(tok.text == "True", tok.span)
                }
                "light-dark"
                    if mode == ExprMode::StyleValue
                        && self.peek().kind == TokenKind::LParen
                        && !self.peek().spaced =>
                {
                    let args = self.parse_call_args_in(ExprMode::StyleValue);
                    let end = self.peek().span.start.max(tok.span.end);
                    Expr::Call {
                        callee: Box::new(Expr::Ident("light-dark".into(), tok.span)),
                        args,
                        span: Span::new(self.module, tok.span.start, end),
                    }
                }
                "light"
                    if mode == ExprMode::StyleValue
                        && self.peek().kind == TokenKind::Minus
                        && !self.peek().spaced
                        && self.peek_at(1).kind == TokenKind::Ident
                        && !self.peek_at(1).spaced
                        && self.peek_at(1).text == "dark"
                        && self.peek_at(2).kind == TokenKind::LParen
                        && !self.peek_at(2).spaced =>
                {
                    self.bump(); // `-`
                    let dark_tok = self.bump(); // `dark`
                    let fn_span = Span::new(self.module, tok.span.start, dark_tok.span.end);
                    let args = self.parse_call_args_in(ExprMode::StyleValue);
                    let end = self.peek().span.start.max(fn_span.end);
                    Expr::Call {
                        callee: Box::new(Expr::Ident("light-dark".into(), fn_span)),
                        args,
                        span: Span::new(self.module, tok.span.start, end),
                    }
                }
                _ => Expr::Ident(tok.text, tok.span),
            },
            TokenKind::LParen => {
                // Thread `ExprMode` through grouping parentheses (`LLP 1229.005` D4.4).
                let e = self.parse_expr_in(mode);
                self.expect(TokenKind::RParen, "`)`");
                e
            }
            TokenKind::LBracket => {
                let mut items = Vec::new();
                while self.peek().kind != TokenKind::RBracket && self.peek().kind != TokenKind::Eof
                {
                    items.push(self.parse_expr());
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                let end = self
                    .expect(TokenKind::RBracket, "`]`")
                    .map(|t| t.span.end)
                    .unwrap_or(tok.span.end);
                Expr::List {
                    items,
                    span: Span::new(self.module, tok.span.start, end),
                }
            }
            TokenKind::LBrace => {
                // Rewind one token so `parse_brace_record_fields` consumes `{`.
                self.pos = self.pos.saturating_sub(1);
                let (fields, end) = self.parse_brace_record_fields();
                Expr::Record {
                    fields,
                    span: Span::new(self.module, tok.span.start, end),
                }
            }
            _ => {
                self.diags.push(SlateDiag::new(
                    "S007",
                    format!("unexpected token `{}` in expression", tok.text),
                    tok.span,
                ));
                Expr::Null(tok.span)
            }
        }
    }
}
