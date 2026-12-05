//! Closed expression parser for bounded TSX matching Contract's Lean-checked expressions.

use super::{PResult, Parser};
use crate::error::TsxError;
use crate::lexer::{lex_at, RawTemplatePart, TokenKind};
use contract_syntax::{BinOp, EnumMatchArm, Expr, IdCarrier, Span, TemplatePart, UnOp};

impl<'a> Parser<'a> {
    pub(crate) fn parse_expr(&mut self) -> PResult<Expr> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> PResult<Expr> {
        let cond = self.parse_or()?;
        if let Some(span) = self.eat(TokenKind::Question) {
            let yes = self.parse_expr()?;
            self.expect(TokenKind::Colon, ":")?;
            let no = self.parse_expr()?;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(yes),
                Box::new(no),
                span,
            ));
        }
        Ok(cond)
    }

    fn parse_or(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek().kind, TokenKind::PipePipe) || self.at_ident("or") {
            let span = self.advance().span;
            let rhs = self.parse_and()?;
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_eq()?;
        while matches!(self.peek().kind, TokenKind::AmpAmp) || self.at_ident("and") {
            let span = self.advance().span;
            let rhs = self.parse_eq()?;
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_cmp()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                _ => break,
            };
            let span = self.advance().span;
            let rhs = self.parse_cmp()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                _ => break,
            };
            let span = self.advance().span;
            let rhs = self.parse_add()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let span = self.advance().span;
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> PResult<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Rem,
                _ => break,
            };
            let span = self.advance().span;
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs), span);
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> PResult<Expr> {
        if let Some(span) = self.eat(TokenKind::Minus) {
            let inner = self.parse_unary()?;
            return Ok(Expr::Unary(UnOp::Neg, Box::new(inner), span));
        }
        if let Some(span) = self.eat(TokenKind::Bang) {
            let inner = self.parse_unary()?;
            return Ok(Expr::Unary(UnOp::Not, Box::new(inner), span));
        }
        if let Some(span) = self.eat_ident("not") {
            let inner = self.parse_unary()?;
            return Ok(Expr::Unary(UnOp::Not, Box::new(inner), span));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> PResult<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(TokenKind::Dot).is_some() {
                let (field, span) = self.expect_ident("member field")?;
                if self.eat(TokenKind::LParen).is_some() {
                    if !contract_syntax::idioms::is_method(&field) {
                        return Err(TsxError::new(
                            "tsx-unknown-method",
                            format!(
                                "method `.{field}(...)` is outside the static bounded-TSX subset"
                            ),
                            contract_syntax::idioms::method_fix(&field),
                            span,
                        ));
                    }
                    let allow_arrow = matches!(field.as_str(), "map" | "filter" | "sortBy");
                    let mut args = vec![expr];
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        if allow_arrow && args.len() == 1 && self.looks_like_arrow_expr() {
                            args.push(self.parse_arrow_callback()?);
                        } else {
                            args.push(self.parse_expr()?);
                        }
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, ")")?;
                    expr = Expr::Call(field, args, span);
                } else if field == "length" {
                    expr = Expr::Call(field, vec![expr], span);
                } else {
                    expr = Expr::Member(Box::new(expr), field, span);
                }
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> PResult<Expr> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Number(n, _) => {
                self.advance();
                Ok(Expr::Number(n, tok.span))
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr::Str(s, tok.span))
            }
            TokenKind::Template(parts) => {
                self.advance();
                let mut out = Vec::new();
                for part in parts {
                    match part {
                        RawTemplatePart::Text(t) => out.push(TemplatePart::Text(t)),
                        RawTemplatePart::Expr(raw, span) => {
                            let sub_tokens = lex_at(&raw, span.line, span.col)
                                .map_err(|mut errs| errs.remove(0))?;
                            let mut sub = Parser {
                                src: &raw,
                                tokens: sub_tokens,
                                pos: 0,
                                route_meta: Vec::new(),
                                in_action: self.in_action,
                            };
                            let inner = sub.parse_expr()?;
                            out.push(TemplatePart::Expr(inner));
                        }
                    }
                }
                Ok(Expr::Template(out, tok.span))
            }
            TokenKind::LBracket => {
                let span = self.advance().span;
                let mut items = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBracket | TokenKind::Eof) {
                    if matches!(self.peek().kind, TokenKind::DotDotDot) {
                        return Err(TsxError::new(
                            "tsx-no-dynamic-spread",
                            "array spread `...` is outside the static bounded-TSX subset",
                            "construct lists with explicit elements or `concat`",
                            self.peek().span,
                        ));
                    }
                    items.push(self.parse_expr()?);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                self.expect(TokenKind::RBracket, "]")?;
                Ok(Expr::List(items, span))
            }
            TokenKind::LParen => {
                // Refuse arbitrary arrow closures in general expression positions.
                if self.looks_like_arrow_expr() {
                    return Err(TsxError::new(
                        "tsx-no-arbitrary-closure",
                        "arbitrary closures are outside the static bounded-TSX subset",
                        "arrow callbacks are admitted only inside `map`, `filter`, `sortBy`, or keyed JSX `.map(...)`",
                        tok.span,
                    ));
                }
                self.advance();
                let inner = self.parse_expr()?;
                self.expect(TokenKind::RParen, ")")?;
                Ok(inner)
            }
            TokenKind::DotDotDot => Err(TsxError::new(
                "tsx-no-dynamic-spread",
                "spread operator `...` is outside the static bounded-TSX subset",
                "pass explicit static arguments or properties",
                tok.span,
            )),
            TokenKind::Ident(name) => {
                if name == "true" {
                    self.advance();
                    return Ok(Expr::Bool(true, tok.span));
                }
                if name == "false" {
                    self.advance();
                    return Ok(Expr::Bool(false, tok.span));
                }
                if name == "none" {
                    self.advance();
                    return Ok(Expr::None(tok.span));
                }
                if name == "match" {
                    return self.parse_inline_match();
                }
                if name == "function" {
                    return Err(TsxError::new(
                        "tsx-no-arbitrary-closure",
                        "nested `function` expressions are outside the static bounded-TSX subset",
                        "declare a top-level `fn` or a component `action` instead",
                        tok.span,
                    ));
                }
                if matches!(self.peek_at(1).kind, TokenKind::FatArrow) {
                    return Err(TsxError::new(
                        "tsx-no-arbitrary-closure",
                        "arbitrary arrow closures are outside the static bounded-TSX subset",
                        "arrow callbacks are admitted only inside `map`, `filter`, `sortBy`, or keyed JSX `.map(...)`",
                        tok.span,
                    ));
                }
                self.check_refused_keyword(&name, tok.span)?;
                self.advance();
                if name == "old" && matches!(self.peek().kind, TokenKind::LParen) {
                    return Err(TsxError::new(
                        "tsx-no-old-form",
                        "`old(...)` is not part of Exact's settled Q9 action semantics (LLP 1172.013 Q9)",
                        "bind the snapshot value with `let prev = slot;` before assigning `slot = ...`",
                        tok.span,
                    ));
                }
                if name == "some" && matches!(self.peek().kind, TokenKind::LParen) {
                    self.advance();
                    let inner = self.parse_expr()?;
                    self.expect(TokenKind::RParen, ")")?;
                    return Ok(Expr::Some(Box::new(inner), tok.span));
                }
                if name == "parseId" && matches!(self.peek().kind, TokenKind::Lt) {
                    return self.parse_parse_id(tok.span);
                }
                // Enum constructor `Enum.Variant` or `Enum.Variant(args...)`
                if name.chars().next().is_some_and(char::is_uppercase)
                    && matches!(self.peek().kind, TokenKind::Dot)
                    && matches!(
                        &self.peek_at(1).kind,
                        TokenKind::Ident(v) if v.chars().next().is_some_and(char::is_uppercase)
                    )
                {
                    self.advance(); // `.`
                    let (variant, _) = self.expect_ident("enum variant")?;
                    let mut args = Vec::new();
                    if self.eat(TokenKind::LParen).is_some() {
                        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                            args.push(self.parse_expr()?);
                            if self.eat(TokenKind::Comma).is_none() {
                                break;
                            }
                        }
                        self.expect(TokenKind::RParen, ")")?;
                    }
                    return Ok(Expr::EnumVariant {
                        enum_name: name,
                        variant,
                        args,
                        span: tok.span,
                    });
                }
                if self.eat(TokenKind::LParen).is_some() {
                    let allow_arrow = matches!(name.as_str(), "map" | "filter" | "sortBy");
                    let mut args = Vec::new();
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        if allow_arrow && args.len() == 1 && self.looks_like_arrow_expr() {
                            args.push(self.parse_arrow_callback()?);
                        } else if matches!(self.peek().kind, TokenKind::Ident(_))
                            && matches!(self.peek_at(1).kind, TokenKind::Eq)
                        {
                            let (aname, aspan) = self.expect_ident("named argument")?;
                            self.advance(); // `=`
                            let val = self.parse_expr()?;
                            args.push(Expr::NamedArg(aname, Box::new(val), aspan));
                        } else {
                            args.push(self.parse_expr()?);
                        }
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, ")")?;
                    return Ok(Expr::Call(name, args, tok.span));
                }
                Ok(Expr::Ident(name, tok.span))
            }
            _ => Err(TsxError::new(
                "tsx-expected-expr",
                format!("expected expression, found `{:?}`", tok.kind),
                "write a literal, identifier, call, or closed bounded-TSX expression",
                tok.span,
            )),
        }
    }

    fn parse_parse_id(&mut self, span: Span) -> PResult<Expr> {
        self.expect(TokenKind::Lt, "<")?;
        let (entity, _) = self.expect_ident("entity name")?;
        let carrier = if self.eat(TokenKind::Comma).is_some() {
            let (c, cspan) = self.expect_ident("carrier")?;
            match c.as_str() {
                "string" => IdCarrier::String,
                "number" => IdCarrier::Number,
                _ => {
                    return Err(TsxError::new(
                        "tsx-invalid-id-carrier",
                        format!("unknown Id carrier `{c}`"),
                        "use `string` or `number`",
                        cspan,
                    ))
                }
            }
        } else {
            IdCarrier::String
        };
        self.expect(TokenKind::Gt, ">")?;
        self.expect(TokenKind::LParen, "(")?;
        let expr = self.parse_expr()?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(Expr::ParseId {
            entity,
            carrier,
            expr: Box::new(expr),
            span,
        })
    }

    fn looks_like_arrow_expr(&self) -> bool {
        if matches!(self.peek().kind, TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::FatArrow)
        {
            return true;
        }
        if !matches!(self.peek().kind, TokenKind::LParen) {
            return false;
        }
        let mut depth = 0usize;
        let mut i = 0usize;
        loop {
            match self.peek_at(i).kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return matches!(self.peek_at(i + 1).kind, TokenKind::FatArrow);
                    }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
    }

    fn parse_arrow_callback(&mut self) -> PResult<Expr> {
        let span = self.peek().span;
        let mut params = Vec::new();
        if self.eat(TokenKind::LParen).is_some() {
            while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                let (p, _) = self.expect_ident("callback parameter")?;
                params.push(p);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            self.expect(TokenKind::RParen, ")")?;
        } else {
            let (p, _) = self.expect_ident("callback parameter")?;
            params.push(p);
        }
        self.expect(TokenKind::FatArrow, "=>")?;
        let body = self.parse_expr()?;
        Ok(Expr::Arrow {
            params,
            body: Box::new(body),
            span,
        })
    }

    fn parse_inline_match(&mut self) -> PResult<Expr> {
        let span = self.advance().span; // `match`
        let paren = self.eat(TokenKind::LParen).is_some();
        let subject = self.parse_expr()?;
        if paren {
            self.expect(TokenKind::RParen, ")")?;
        }
        self.expect(TokenKind::LBrace, "{")?;
        // Peek first arm to distinguish `option` match (`some`/`none`) from payload `EnumMatch`.
        let mut is_option_match = false;
        let mut some_arm: Option<(String, Expr)> = None;
        let mut none_arm: Option<Expr> = None;
        let mut enum_arms: Vec<EnumMatchArm> = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            self.eat_ident("case");
            let (first, arm_span) = self.expect_ident("match arm pattern")?;
            if first == "some" {
                is_option_match = true;
                self.expect(TokenKind::LParen, "(")?;
                let (var, _) = self.expect_ident("some variable")?;
                self.expect(TokenKind::RParen, ")")?;
                self.expect(TokenKind::FatArrow, "=>")?;
                let body = self.parse_expr()?;
                some_arm = Some((var, body));
            } else if first == "none" {
                is_option_match = true;
                self.expect(TokenKind::FatArrow, "=>")?;
                let body = self.parse_expr()?;
                none_arm = Some(body);
            } else {
                let (qualifier, variant) = if self.eat(TokenKind::Dot).is_some() {
                    let (v, _) = self.expect_ident("variant name")?;
                    (Some(first), v)
                } else {
                    (None, first)
                };
                let mut bindings = Vec::new();
                if self.eat(TokenKind::LParen).is_some() {
                    while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                        let (b, _) = self.expect_ident("payload binding")?;
                        bindings.push(b);
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, ")")?;
                }
                self.expect(TokenKind::FatArrow, "=>")?;
                let body = self.parse_expr()?;
                enum_arms.push(EnumMatchArm {
                    qualifier,
                    variant,
                    bindings,
                    body,
                    span: arm_span,
                });
            }
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace, "}")?;
        if is_option_match {
            let (var, some) = some_arm.ok_or_else(|| {
                TsxError::new(
                    "tsx-incomplete-match",
                    "`match` over option requires a `case some(x) => ...` arm",
                    "add `case some(x) => ...`",
                    span,
                )
            })?;
            let none = none_arm.ok_or_else(|| {
                TsxError::new(
                    "tsx-incomplete-match",
                    "`match` over option requires a `case none => ...` arm",
                    "add `case none => ...`",
                    span,
                )
            })?;
            Ok(Expr::Match {
                subject: Box::new(subject),
                var,
                some: Box::new(some),
                none: Box::new(none),
                span,
            })
        } else {
            Ok(Expr::EnumMatch {
                subject: Box::new(subject),
                arms: enum_arms,
                span,
            })
        }
    }
}
