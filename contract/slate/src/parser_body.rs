//! Contract Slate statement, view, expression, and interpolation parser (`LLP 1225.000` D1).

use crate::cst::*;
use crate::lexer::lex;
use crate::parser::Parser;
use contract_hir_api::Span;

impl Parser {
    pub(crate) fn parse_stmt_block(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented statement block after `:`",
                self.peek().span,
            ));
            return stmts;
        }
        while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Dedent {
                break;
            }
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            stmts.push(self.parse_stmt());
        }
        self.eat(TokenKind::Dedent);
        stmts
    }

    fn parse_stmt(&mut self) -> Stmt {
        let span = self.peek().span;
        if self.eat_kw("let") {
            let name = self.expect_ident("local name");
            self.expect(TokenKind::Eq, "`=`");
            let expr = self.parse_expr();
            self.skip_newlines();
            return Stmt::Let { name, expr, span };
        }
        if self.eat_kw("if") {
            let cond = self.parse_expr();
            self.expect(TokenKind::Colon, "`:`");
            let then_body = self.parse_stmt_block();
            let mut elif_branches = Vec::new();
            let mut else_body = Vec::new();
            loop {
                self.skip_newlines();
                if self.eat_kw("elif") {
                    let c = self.parse_expr();
                    self.expect(TokenKind::Colon, "`:`");
                    elif_branches.push((c, self.parse_stmt_block()));
                } else if self.eat_kw("else") {
                    self.expect(TokenKind::Colon, "`:`");
                    else_body = self.parse_stmt_block();
                    break;
                } else {
                    break;
                }
            }
            return Stmt::If {
                cond,
                then_body,
                elif_branches,
                else_body,
                span,
            };
        }
        if self.eat_kw("return") {
            let expr = if matches!(
                self.peek().kind,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            ) {
                None
            } else {
                Some(self.parse_expr())
            };
            self.skip_newlines();
            return Stmt::Return { expr, span };
        }
        if self.eat_kw("send") {
            let slot = self.expect_ident("send slot");
            let args = self.parse_call_args();
            self.skip_newlines();
            return Stmt::Send { slot, args, span };
        }
        if self.eat_kw("emit") {
            let event = self.expect_ident("event name");
            let args = self.parse_call_args();
            self.skip_newlines();
            return Stmt::Emit { event, args, span };
        }
        if self.eat_kw("focus") {
            let anchor = self
                .expect(TokenKind::HashWord, "`#id` anchor")
                .map(|t| t.text)
                .unwrap_or_default();
            self.skip_newlines();
            return Stmt::Focus { anchor, span };
        }
        if self.eat_kw("abort") {
            self.skip_newlines();
            return Stmt::Abort { span };
        }
        if self.peek().kind == TokenKind::Ident && self.peek_at(1).kind == TokenKind::Eq {
            let target = self.bump().text;
            self.bump();
            let expr = self.parse_expr();
            self.skip_newlines();
            return Stmt::Assign { target, expr, span };
        }
        let expr = self.parse_expr();
        self.skip_newlines();
        Stmt::Expr { expr, span }
    }

    pub(crate) fn parse_view_block(&mut self) -> Vec<ViewNode> {
        let mut nodes = Vec::new();
        self.skip_newlines();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented view block after `:`",
                self.peek().span,
            ));
            return nodes;
        }
        while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Dedent {
                break;
            }
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            nodes.push(self.parse_view_node());
        }
        self.eat(TokenKind::Dedent);
        nodes
    }

    fn parse_view_node(&mut self) -> ViewNode {
        let span = self.peek().span;
        if self.eat(TokenKind::Question) {
            self.skip_newlines();
            return ViewNode::Hole(span);
        }
        if self.eat_kw("let") {
            let name = self.expect_ident("view local");
            self.expect(TokenKind::Eq, "`=`");
            let expr = self.parse_expr();
            self.skip_newlines();
            return ViewNode::Let { name, expr, span };
        }
        if self.eat_kw("if") {
            let cond = self.parse_expr();
            self.expect(TokenKind::Colon, "`:`");
            let then_children = self.parse_view_block();
            let mut elif_branches = Vec::new();
            let mut else_children = Vec::new();
            loop {
                self.skip_newlines();
                if self.eat_kw("elif") {
                    let c = self.parse_expr();
                    self.expect(TokenKind::Colon, "`:`");
                    elif_branches.push((c, self.parse_view_block()));
                } else if self.eat_kw("else") {
                    self.expect(TokenKind::Colon, "`:`");
                    else_children = self.parse_view_block();
                    break;
                } else {
                    break;
                }
            }
            return ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                span,
            };
        }
        if self.eat_kw("for") {
            let item = self.expect_ident("loop item");
            let index = if self.eat(TokenKind::Comma) {
                Some(self.expect_ident("loop index"))
            } else {
                None
            };
            self.eat_kw("in");
            let list = self.parse_expr();
            self.eat_kw("key");
            self.expect(TokenKind::Eq, "`=` after `key`");
            let key = self.parse_expr();
            self.expect(TokenKind::Colon, "`:`");
            let body = self.parse_view_block();
            self.skip_newlines();
            let empty = if self.eat_kw("empty") {
                self.expect(TokenKind::Colon, "`:`");
                self.parse_view_block()
            } else {
                Vec::new()
            };
            return ViewNode::For {
                item,
                index,
                list,
                key,
                body,
                empty,
                span,
            };
        }
        if self.eat_kw("slot") {
            let name = if self.peek().kind == TokenKind::Ident {
                Some(self.bump().text)
            } else {
                None
            };
            let mut params = Vec::new();
            if self.eat(TokenKind::LParen) {
                while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                    let pn = self.expect_ident("slot param");
                    let pv = if self.eat(TokenKind::Eq) {
                        self.parse_expr()
                    } else {
                        Expr::Ident(pn.clone(), span)
                    };
                    params.push((pn, pv));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "`)`");
            }
            let fallback = if self.eat(TokenKind::Colon) {
                self.parse_view_block()
            } else {
                self.skip_newlines();
                Vec::new()
            };
            return ViewNode::SlotOutlet {
                name,
                params,
                fallback,
                span,
            };
        }
        if self.eat_kw("fill") {
            let name = if self.peek().kind == TokenKind::Ident {
                Some(self.bump().text)
            } else {
                None
            };
            let mut binders = Vec::new();
            if self.eat(TokenKind::LParen) {
                while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                    binders.push(self.expect_ident("fill binder"));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "`)`");
            }
            self.expect(TokenKind::Colon, "`:`");
            let body = self.parse_view_block();
            return ViewNode::SlotFill {
                name,
                binders,
                body,
                span,
            };
        }

        let head = self.expect_ident("element or component tag");
        let anchor = if self.peek().kind == TokenKind::HashWord && !self.peek().spaced {
            Some(self.bump().text)
        } else {
            None
        };
        let mut attrs = Vec::new();
        if self.peek().kind == TokenKind::LParen {
            if self.peek().spaced {
                self.diags.push(
                    SlateDiag::new(
                        "S011",
                        format!("remove space before `(` on `{head}(...)`"),
                        self.peek().span,
                    )
                    .with_fix(format!("write `{head}(...)` without a space")),
                );
            }
            self.bump();
            while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                let aspan = self.peek().span;
                let aname = self.expect_ident("attribute name");
                let value = if self.eat(TokenKind::Eq) {
                    self.parse_expr()
                } else {
                    Expr::Ident(aname.clone(), aspan)
                };
                attrs.push(ViewAttr {
                    name: aname,
                    value,
                    span: aspan,
                });
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`");
        }
        let inline_content = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr())
        } else if self.peek().kind == TokenKind::Str {
            Some(self.parse_primary())
        } else {
            None
        };
        let children = if self.eat(TokenKind::Colon) {
            self.parse_view_block()
        } else {
            self.skip_newlines();
            Vec::new()
        };

        if head.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            ViewNode::ComponentUse {
                name: head,
                anchor,
                attrs,
                children,
                span,
            }
        } else {
            ViewNode::Element {
                tag: head,
                anchor,
                attrs,
                inline_content,
                children,
                span,
            }
        }
    }

    pub(crate) fn parse_call_args(&mut self) -> Vec<Expr> {
        let mut args = Vec::new();
        if !self.eat(TokenKind::LParen) {
            return args;
        }
        while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
            args.push(self.parse_expr());
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "`)`");
        args
    }

    pub(crate) fn parse_expr(&mut self) -> Expr {
        let cond = self.parse_or();
        if self.eat(TokenKind::Question) {
            let yes = self.parse_expr();
            self.expect(TokenKind::Colon, "`:` in ternary expression");
            let no = self.parse_expr();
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

    fn parse_or(&mut self) -> Expr {
        let mut lhs = self.parse_and();
        while self.eat(TokenKind::PipePipe) {
            let rhs = self.parse_and();
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Binary {
                op: BinOp::Or,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_and(&mut self) -> Expr {
        let mut lhs = self.parse_cmp();
        while self.eat(TokenKind::AmpAmp) {
            let rhs = self.parse_cmp();
            let span = Span::new(self.module, lhs.span().start, rhs.span().end);
            lhs = Expr::Binary {
                op: BinOp::And,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    fn parse_cmp(&mut self) -> Expr {
        let mut lhs = self.parse_add();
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
            let rhs = self.parse_add();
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

    fn parse_add(&mut self) -> Expr {
        let mut lhs = self.parse_mul();
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul();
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

    fn parse_mul(&mut self) -> Expr {
        let mut lhs = self.parse_unary();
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
            let rhs = self.parse_unary();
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

    fn parse_unary(&mut self) -> Expr {
        let span = self.peek().span;
        if self.eat(TokenKind::Minus) {
            let e = self.parse_unary();
            let s = Span::new(self.module, span.start, e.span().end);
            return Expr::Unary {
                op: UnOp::Neg,
                expr: Box::new(e),
                span: s,
            };
        }
        if self.eat(TokenKind::Bang) {
            let e = self.parse_unary();
            let s = Span::new(self.module, span.start, e.span().end);
            return Expr::Unary {
                op: UnOp::Not,
                expr: Box::new(e),
                span: s,
            };
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut expr = self.parse_primary();
        loop {
            if self.eat(TokenKind::Dot) {
                let field = self.expect_ident("field name");
                let span = Span::new(self.module, expr.span().start, self.peek().span.start);
                expr = Expr::Field {
                    base: Box::new(expr),
                    field,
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
            } else {
                break;
            }
        }
        expr
    }

    fn parse_primary(&mut self) -> Expr {
        let tok = self.bump();
        match tok.kind {
            TokenKind::Int => Expr::Int(tok.text.parse().unwrap_or(0), tok.span),
            TokenKind::Float => Expr::Float(tok.text.parse().unwrap_or(0.0), tok.span),
            TokenKind::Str => self.split_interpolation(tok.text, tok.span),
            TokenKind::HashWord => Expr::HexColor(format!("#{}", tok.text), tok.span),
            TokenKind::Question => Expr::Hole(tok.span),
            TokenKind::Ident => match tok.text.as_str() {
                "true" => Expr::Bool(true, tok.span),
                "false" => Expr::Bool(false, tok.span),
                "null" => Expr::Null(tok.span),
                _ => Expr::Ident(tok.text, tok.span),
            },
            TokenKind::LParen => {
                let e = self.parse_expr();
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
                let mut fields = Vec::new();
                while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                    let k = self.expect_ident("record field name");
                    if self.peek().kind == TokenKind::Eq {
                        let eq = self.bump();
                        self.diags.push(
                            SlateDiag::new(
                                "S010",
                                "brace record literal fields use `:`, not `=`",
                                eq.span,
                            )
                            .with_fix("replace `=` with `:`"),
                        );
                    } else {
                        self.expect(TokenKind::Colon, "`:` in record literal");
                    }
                    let v = self.parse_expr();
                    fields.push((k, v));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                let end = self
                    .expect(TokenKind::RBrace, "`}`")
                    .map(|t| t.span.end)
                    .unwrap_or(tok.span.end);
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

    fn split_interpolation(&mut self, raw: String, span: Span) -> Expr {
        if !raw.contains('{') {
            return Expr::Str(raw.replace("\\{", "{").replace("\\}", "}"), span);
        }
        let mut parts = Vec::new();
        let mut lit = String::new();
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'\\'
                && i + 1 < bytes.len()
                && (bytes[i + 1] == b'{' || bytes[i + 1] == b'}')
            {
                lit.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if bytes[i] == b'{' {
                if !lit.is_empty() {
                    parts.push(Expr::Str(std::mem::take(&mut lit), span));
                }
                i += 1;
                let expr_start = i;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'{' {
                        depth += 1;
                    } else if bytes[i] == b'}' {
                        depth -= 1;
                    }
                    if depth > 0 {
                        i += 1;
                    }
                }
                let sub_src = &raw[expr_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                let mut sub_diags = Vec::new();
                let mut none_sink = None;
                let toks = lex(self.module, sub_src, &mut none_sink, &mut sub_diags);
                self.diags.extend(sub_diags);
                let mut sub_p = Parser {
                    module: self.module,
                    tokens: toks,
                    pos: 0,
                    diags: Vec::new(),
                };
                parts.push(sub_p.parse_expr());
                self.diags.extend(sub_p.diags);
                continue;
            }
            let ch = raw[i..].chars().next().unwrap();
            lit.push(ch);
            i += ch.len_utf8();
        }
        if !lit.is_empty() {
            parts.push(Expr::Str(lit, span));
        }
        if parts.len() == 1 {
            parts.into_iter().next().unwrap()
        } else {
            Expr::Interpolated(parts, span)
        }
    }
}
