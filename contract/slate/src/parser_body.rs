//! Contract Slate v1 statement, view, expression, and interpolation parser
//! (`LLP 1225.000` D1, `LLP 1229.001` D1).

use crate::cst::*;
use crate::parser::{ExprMode, Parser};
use crate::props_table::{is_anchor_prop, is_style_prop};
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
    pub(crate) fn expect_indented_block_start(&mut self, what: &str) -> bool {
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
                .with_fix("replace `send` with `start`")
                .with_machine_fix(
                    "Replace `send` with `start`",
                    sspan.start,
                    sspan.end,
                    "start",
                ),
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

    pub(crate) fn parse_view_node(&mut self) -> ViewNode {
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
                let key_end = self.tokens[self.pos - 1].span.end;
                if !self.eat(TokenKind::Eq) {
                    let next_span = self.peek().span;
                    self.diags.push(
                        SlateDiag::new("S016", "`for ... key=...` requires `=`", next_span)
                            .with_fix("write `key=...`")
                            .with_machine_fix(
                                "Insert `=` after `key`",
                                key_end,
                                next_span.start,
                                "=",
                            ),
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
                let lparen_span = self.peek().span;
                let prev_end = self
                    .pos
                    .checked_sub(1)
                    .and_then(|idx| self.tokens.get(idx))
                    .map_or(lparen_span.start, |t| t.span.end);
                self.diags.push(
                    SlateDiag::new(
                        "S011",
                        format!("remove space before `(` on `{head}(...)`"),
                        lparen_span,
                    )
                    .with_fix(format!("write `{head}(...)` without a space"))
                    .with_machine_fix(
                        format!("Remove space before `(` on `{head}(...)`"),
                        prev_end,
                        lparen_span.start,
                        "",
                    ),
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

    pub(crate) fn parse_view_attr_list(&mut self, allow_style_props: bool) -> Vec<ViewAttr> {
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
}
