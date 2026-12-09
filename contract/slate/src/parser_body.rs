//! Contract Slate v1 statement, view, expression, and interpolation parser
//! (`LLP 1225.000` D1, `LLP 1229.001` D1).

use crate::cst::*;
use crate::parser::{ExprMode, Parser};
use crate::props_table::{is_anchor_prop, is_style_prop, is_valid_hex_color};
use contract_hir_api::Span;

impl Parser<'_> {
    /// Parse an expression after `=`, admitting a single `+2`-indented continuation
    /// expression on the next line (including `match expr:` blocks; `LLP 1229.001` D1.2).
    pub(crate) fn parse_continuation_expr(&mut self, mode: ExprMode) -> Expr {
        if self.peek().kind == TokenKind::Newline {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                let expr = self.parse_expr_in(mode);
                self.skip_newlines();
                self.eat(TokenKind::Dedent);
                return expr;
            }
            let tok = self.peek().clone();
            self.diags.push(SlateDiag::new(
                "S001",
                "expected `+2`-indented continuation expression after trailing `=`",
                tok.span,
            ));
            return Expr::Null(tok.span);
        }
        let expr = self.parse_expr_in(mode);
        self.skip_newlines();
        expr
    }

    /// Require that a block-opening `:` is followed by `NEWLINE INDENT` (never a
    /// single-line `if flag: p "x"` or `row: p "x"`, `LLP 1229.001` D1.2).
    fn expect_indented_block_start(&mut self, what: &str) -> bool {
        if self.peek().kind != TokenKind::Newline {
            let tok = self.peek().clone();
            self.diags.push(
                SlateDiag::new(
                    "S001",
                    format!(
                        "single-line `{what}` after `:` is refused; start a `+2`-indented block on the next line"
                    ),
                    tok.span,
                )
                .with_fix("move the body to the next line indented by 2 spaces"),
            );
            while !matches!(
                self.peek().kind,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            ) {
                self.bump();
            }
            self.skip_newlines();
            return false;
        }
        self.skip_newlines();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                format!("expected `+2`-indented {what} after `:`"),
                self.peek().span,
            ));
            return false;
        }
        true
    }

    pub(crate) fn parse_stmt_block(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        if !self.expect_indented_block_start("statement block") {
            return stmts;
        }
        while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Dedent {
                break;
            }
            let before = self.pos;
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            stmts.push(self.parse_stmt());
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        stmts
    }

    fn parse_stmt(&mut self) -> Stmt {
        let span = self.peek().span;
        if self.eat_kw("let") {
            let name = self.expect_ident("local name");
            let ty = if self.eat(TokenKind::Colon) {
                Some(self.parse_type_expr())
            } else {
                None
            };
            self.expect(TokenKind::Eq, "`=`");
            let expr = self.parse_continuation_expr(ExprMode::General);
            return Stmt::Let {
                name,
                ty,
                expr,
                span,
            };
        }
        if self.eat_kw("if") {
            if self.eat_kw("let") {
                let name = self.expect_ident("bound local name");
                self.expect(TokenKind::Eq, "`=`");
                let expr = self.parse_expr();
                self.expect(TokenKind::Colon, "`:`");
                let then_body = self.parse_stmt_block();
                self.skip_newlines();
                let else_body = if self.eat_kw("else") {
                    self.expect(TokenKind::Colon, "`:`");
                    self.parse_stmt_block()
                } else {
                    Vec::new()
                };
                return Stmt::IfLet {
                    name,
                    expr,
                    then_body,
                    else_body,
                    span,
                };
            }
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
        if self.eat_kw("match") {
            let subject = self.parse_expr();
            self.expect(TokenKind::Colon, "`:`");
            let mut arms = Vec::new();
            if self.expect_indented_block_start("match arms") {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    let before = self.pos;
                    let pat = self.parse_match_pattern();
                    self.expect(TokenKind::Colon, "`:`");
                    let body = self.parse_stmt_block();
                    arms.push((pat, body));
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
            return Stmt::Match {
                subject,
                arms,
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
        // Canonical Slate v1 send launch: `start s(args)` or polymorphic `start s = src(args)`.
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "start"
            && self.peek_at(1).kind == TokenKind::Ident
            && matches!(self.peek_at(2).kind, TokenKind::LParen | TokenKind::Eq)
        {
            self.bump(); // `start`
            let slot = self.expect_ident("send slot");
            let (source, args) = if self.eat(TokenKind::Eq) {
                let mut src = self.expect_ident("source name");
                if self.eat(TokenKind::Dot) {
                    let method = self.expect_ident("source method");
                    src = format!("{src}.{method}");
                }
                let call_args = self.parse_call_args();
                (Some(src), call_args)
            } else {
                (None, self.parse_call_args())
            };
            self.skip_newlines();
            return Stmt::Send {
                slot,
                source,
                args,
                span,
            };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "send"
            && self.peek_at(1).kind == TokenKind::Ident
        {
            let sspan = self.bump().span;
            let slot = self.expect_ident("send slot");
            let args = self.parse_call_args();
            self.diags.push(
                SlateDiag::new(
                    "S018",
                    format!("use `start {slot}(...)` to start a send, not `send {slot}(...)`"),
                    sspan,
                )
                .with_fix(format!("replace `send` with `start`")),
            );
            self.skip_newlines();
            return Stmt::Send {
                slot,
                source: None,
                args,
                span,
            };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "emit"
            && self.peek_at(1).kind == TokenKind::Ident
            && !matches!(self.peek_at(1).kind, TokenKind::Eq)
        {
            self.bump();
            let event = self.expect_ident("event name");
            let args = self.parse_call_args();
            self.skip_newlines();
            return Stmt::Emit { event, args, span };
        }
        if self.peek().kind == TokenKind::Ident
            && matches!(self.peek().text.as_str(), "go" | "replace")
            && self.peek_at(1).kind == TokenKind::Ident
        {
            let replace = self.bump().text == "replace";
            let mut target = self.expect_ident("route name");
            if self.eat(TokenKind::Dot) {
                let sub = self.expect_ident("route member");
                target = format!("{target}.{sub}");
            }
            let args = if self.peek().kind == TokenKind::LParen {
                self.parse_call_args()
            } else {
                Vec::new()
            };
            self.skip_newlines();
            return Stmt::Go {
                target,
                args,
                replace,
                span,
            };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "back"
            && matches!(
                self.peek_at(1).kind,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            )
        {
            self.bump();
            self.skip_newlines();
            return Stmt::Back { span };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "reload"
            && self.peek_at(1).kind == TokenKind::Ident
        {
            self.bump();
            let target = self.expect_ident("load name");
            self.skip_newlines();
            return Stmt::Reload { target, span };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "reset"
            && self.peek_at(1).kind == TokenKind::Ident
        {
            self.bump();
            let target = self.expect_ident("send or state name");
            self.skip_newlines();
            return Stmt::Reset { target, span };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "focus"
            && self.peek_at(1).kind == TokenKind::HashWord
        {
            self.bump();
            let anchor = self.bump().text;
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
            let expr = self.parse_continuation_expr(ExprMode::General);
            return Stmt::Assign { target, expr, span };
        }
        let expr = self.parse_expr();
        self.skip_newlines();
        Stmt::Expr { expr, span }
    }

    pub(crate) fn parse_view_block(&mut self) -> Vec<ViewNode> {
        let mut nodes = Vec::new();
        if !self.expect_indented_block_start("view block") {
            return nodes;
        }
        while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Dedent {
                break;
            }
            let before = self.pos;
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            nodes.push(self.parse_view_node());
            if self.pos == before {
                self.bump();
            }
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
            let expr = self.parse_continuation_expr(ExprMode::General);
            return ViewNode::Let { name, expr, span };
        }
        if self.eat_kw("if") {
            if self.eat_kw("let") {
                let name = self.expect_ident("bound local");
                self.expect(TokenKind::Eq, "`=`");
                let expr = self.parse_expr();
                self.expect(TokenKind::Colon, "`:`");
                let then_children = self.parse_view_block();
                self.skip_newlines();
                let else_children = if self.eat_kw("else") {
                    self.expect(TokenKind::Colon, "`:`");
                    self.parse_view_block()
                } else {
                    Vec::new()
                };
                return ViewNode::IfLet {
                    name,
                    expr,
                    then_children,
                    else_children,
                    span,
                };
            }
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
        if self.eat_kw("match") {
            let subject = self.parse_expr();
            self.expect(TokenKind::Colon, "`:`");
            let mut arms = Vec::new();
            if self.expect_indented_block_start("match view arms") {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    let before = self.pos;
                    let pat = self.parse_match_pattern();
                    self.expect(TokenKind::Colon, "`:`");
                    let body = self.parse_view_block();
                    arms.push((pat, body));
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
            return ViewNode::Match {
                subject,
                arms,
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
            let key = if self.eat_kw("key") {
                if !self.eat(TokenKind::Eq) {
                    self.diags.push(
                        SlateDiag::new("S016", "`for ... key=...` requires `=`", self.peek().span)
                            .with_fix("write `key=...`"),
                    );
                }
                Some(self.parse_expr())
            } else {
                None
            };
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
        if self.eat_kw("chrome") {
            let name = self.expect_ident("chrome outlet name");
            self.expect(TokenKind::Colon, "`:`");
            let body = self.parse_view_block();
            return ViewNode::Chrome { name, body, span };
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "with"
            && self.peek_at(1).kind == TokenKind::Ident
            && self.peek_at(1).text == "style"
        {
            self.bump(); // `with`
            self.bump(); // `style`
            let attrs = self.parse_view_attr_list(true);
            self.expect(TokenKind::Colon, "`:`");
            let body = self.parse_view_block();
            return ViewNode::WithStyle { attrs, body, span };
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
            if self.eat(TokenKind::Eq) {
                let expr = self.parse_continuation_expr(ExprMode::General);
                return ViewNode::SlotFill {
                    name,
                    binders,
                    inline_expr: Some(expr),
                    body: Vec::new(),
                    span,
                };
            }
            self.expect(TokenKind::Colon, "`:`");
            let body = self.parse_view_block();
            return ViewNode::SlotFill {
                name,
                binders,
                inline_expr: None,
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
        let is_component = head.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        let mut attrs = Vec::new();
        let mut positional_content = None;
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
            let (parsed_pos, parsed_attrs) = self.parse_view_attr_list_with_pos(!is_component);
            positional_content = parsed_pos;
            attrs = parsed_attrs;
        }
        if let Some(anc) = &anchor {
            if let Some(id_attr) = attrs.iter().find(|a| a.name == "id") {
                self.diags.push(
                    SlateDiag::new(
                        "S019",
                        format!(
                            "element `{head}#{anc}` cannot also declare `id=` (`LLP 1229.005` D3.3)"
                        ),
                        id_attr.span,
                    )
                    .with_fix("remove either `#anchor` or the duplicate `id=` attribute"),
                );
            }
        }
        let inline_content = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr())
        } else if positional_content.is_some() {
            positional_content
        } else if !is_component && matches!(self.peek().kind, TokenKind::Str) {
            Some(self.parse_primary(ExprMode::General))
        } else if !is_component
            && matches!(
                head.as_str(),
                "text" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "span"
            )
            && !matches!(
                self.peek().kind,
                TokenKind::Colon | TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            )
        {
            Some(self.parse_expr())
        } else {
            None
        };
        let children = if self.eat(TokenKind::Colon) {
            self.parse_view_block()
        } else {
            self.skip_newlines();
            Vec::new()
        };

        if is_component {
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

    fn parse_view_attr_list(&mut self, allow_style_props: bool) -> Vec<ViewAttr> {
        self.parse_view_attr_list_with_pos(allow_style_props).1
    }

    fn parse_view_attr_list_with_pos(
        &mut self,
        allow_style_props: bool,
    ) -> (Option<Expr>, Vec<ViewAttr>) {
        let mut positional = None;
        let mut attrs = Vec::new();
        if !self.eat(TokenKind::LParen) {
            return (positional, attrs);
        }
        let mut first = true;
        while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
            let before = self.pos;
            // Positional content expression on elements, e.g. `text(n.title, color=...)`,
            // `text(price, ...)`, `text(alertText)`, `image(img, ...)`.
            let is_named = (self.peek().kind == TokenKind::Minus
                && self.peek_at(1).kind == TokenKind::Ident
                && !self.peek_at(1).spaced
                && self.peek_at(2).kind == TokenKind::Eq)
                || (self.peek().kind == TokenKind::Ident
                    && (self.peek_at(1).kind == TokenKind::Eq
                        || (matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
                            && matches!(
                                self.peek().text.as_str(),
                                "disabled"
                                    | "checked"
                                    | "hidden"
                                    | "readonly"
                                    | "readOnly"
                                    | "required"
                                    | "autofocus"
                                    | "multiple"
                                    | "open"
                                    | "virtualized"
                                    | "selected"
                            ))));
            if first && allow_style_props && !is_named {
                positional = Some(self.parse_expr());
                first = false;
                if !self.eat(TokenKind::Comma) {
                    break;
                }
                if self.pos == before {
                    self.bump();
                }
                continue;
            }
            first = false;
            let aspan = self.peek().span;
            let aname = self.expect_prop_name("attribute name");
            let mode = if is_anchor_prop(&aname) {
                ExprMode::AnchorProp
            } else if allow_style_props && is_style_prop(&aname) {
                ExprMode::StyleValue
            } else {
                ExprMode::General
            };
            let value = if self.eat(TokenKind::Eq) {
                self.parse_expr_in(mode)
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
            if self.pos == before {
                self.bump();
            }
        }
        self.expect(TokenKind::RParen, "`)`");
        (positional, attrs)
    }

    pub(crate) fn parse_call_args(&mut self) -> Vec<Expr> {
        self.parse_call_args_in(ExprMode::General)
    }

    pub(crate) fn parse_call_args_in(&mut self, mode: ExprMode) -> Vec<Expr> {
        let mut args = Vec::new();
        if !self.eat(TokenKind::LParen) {
            return args;
        }
        while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
            if self.peek().kind == TokenKind::Ident && self.peek_at(1).kind == TokenKind::Eq {
                let nspan = self.peek().span;
                let name = self.bump().text;
                self.bump(); // `=`
                let val = self.parse_expr_in(mode);
                let span = Span::new(self.module, nspan.start, val.span().end);
                args.push(Expr::NamedArg {
                    name,
                    value: Box::new(val),
                    span,
                });
            } else {
                args.push(self.parse_expr_in(mode));
            }
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "`)`");
        args
    }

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
        if self.eat(TokenKind::Question) {
            let yes = self.parse_expr_in(mode);
            self.expect(TokenKind::Colon, "`:` in ternary expression");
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

    fn parse_match_pattern(&mut self) -> MatchPattern {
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
        while self.eat(TokenKind::PipePipe) {
            let rhs = self.parse_and(mode);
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

    fn parse_and(&mut self, mode: ExprMode) -> Expr {
        let mut lhs = self.parse_cmp(mode);
        while self.eat(TokenKind::AmpAmp) {
            let rhs = self.parse_cmp(mode);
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
        self.parse_postfix(mode)
    }

    fn parse_postfix(&mut self, mode: ExprMode) -> Expr {
        let mut expr = self.parse_primary(mode);
        loop {
            if self.eat(TokenKind::Dot) {
                let field = self.expect_ident("field name");
                let span = Span::new(self.module, expr.span().start, self.peek().span.start);
                expr = Expr::Field {
                    base: Box::new(expr),
                    field,
                    optional: false,
                    span,
                };
            } else if self.eat(TokenKind::QuestionDot) {
                let field = self.expect_ident("optional field name");
                let span = Span::new(self.module, expr.span().start, self.peek().span.start);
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
                    .with_fix("replace `=` with `:`"),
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

    fn parse_primary(&mut self, mode: ExprMode) -> Expr {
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
