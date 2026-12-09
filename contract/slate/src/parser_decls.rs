//! Contract Slate v1 top-level & member declaration parsers (`LLP 1229.001` D1):
//! `routes`, `api`, `source`, `enum`, `collection`, `style`, `tokens`, `fn`, `task`,
//! `provide`, `inject`, `test`, and `sum`/`refinement` types.

use crate::cst::*;
use crate::parser::{ExprMode, Parser};
use contract_hir_api::Span;

impl Parser<'_> {
    pub(crate) fn parse_routes_decl(&mut self) -> Option<RoutesDecl> {
        let span = self.bump().span; // `routes`
        let name = self.expect_ident("routes name");
        self.expect(TokenKind::Colon, "`:` after routes header");
        self.skip_newlines();
        let mut items = Vec::new();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented route items after `routes ...:`",
                self.peek().span,
            ));
            return Some(RoutesDecl { name, items, span });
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
            items.push(self.parse_route_item());
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        Some(RoutesDecl { name, items, span })
    }

    fn parse_route_item(&mut self) -> RouteItem {
        let span = self.peek().span;
        // `redirect "/from" -> name` (unless followed by a path string as a child route named `redirect`?
        // Per EBNF: `Redirect ::= "redirect" StringLit "->" Ident NEWLINE`, so peek_at(2) == Arrow).
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "redirect"
            && self.peek_at(1).kind == TokenKind::Str
            && self.peek_at(2).kind == TokenKind::Arrow
        {
            self.bump(); // `redirect`
            let from = self.bump().text;
            self.bump(); // `->`
            let to = self.expect_ident("redirect target route name");
            self.skip_newlines();
            return RouteItem::Redirect { from, to, span };
        }
        // `notfound Target? Attrs` (if peek_at(1) is NOT a path string, it's NotFound).
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "notfound"
            && self.peek_at(1).kind != TokenKind::Str
        {
            self.bump(); // `notfound`
            let target = self.parse_optional_route_target();
            let (render, presentation) = self.parse_route_attrs();
            self.skip_newlines();
            return RouteItem::NotFound {
                target,
                render,
                presentation,
                span,
            };
        }
        // `tab name "/path" ...` (if peek_at(1) is Ident and peek_at(2) is Str, it's TabRoute).
        let is_tab = self.peek().kind == TokenKind::Ident
            && self.peek().text == "tab"
            && self.peek_at(1).kind == TokenKind::Ident
            && self.peek_at(2).kind == TokenKind::Str;
        if is_tab {
            self.bump(); // `tab`
        }
        let name = self.expect_ident("route name");
        let pattern = self
            .expect(TokenKind::Str, "route path string")
            .map(|t| t.text)
            .unwrap_or_default();
        let target = self.parse_optional_route_target();
        let (render, presentation) = self.parse_route_attrs();
        if self.eat_kw("under") {
            let uspan = self.peek().span;
            let parent = self.expect_ident("parent route");
            self.diags.push(
                SlateDiag::new(
                    "S017",
                    format!("`under {parent}` is retired in Slate v1; nest child routes under the parent's `:` block"),
                    uspan,
                )
                .with_fix("indent child route under its parent route's `:` block"),
            );
        }
        let mut children = Vec::new();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if !self.eat(TokenKind::Indent) {
                self.diags.push(SlateDiag::new(
                    "S001",
                    "expected indented child routes after `:`",
                    self.peek().span,
                ));
            } else {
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
                    children.push(self.parse_route_item());
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        } else {
            self.skip_newlines();
        }
        RouteItem::Route {
            is_tab,
            name,
            pattern,
            target,
            render,
            presentation,
            children,
            span,
        }
    }

    fn parse_optional_route_target(&mut self) -> Option<RouteTarget> {
        if self.peek().kind == TokenKind::Ident
            && self
                .peek()
                .text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
        {
            let component = self.bump().text;
            let mut args = Vec::new();
            if self.eat(TokenKind::LParen) {
                while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                    let arg_name = self.expect_ident("route target argument");
                    let val = if self.eat(TokenKind::Eq) {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    args.push((arg_name, val));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "`)`");
            }
            Some(RouteTarget { component, args })
        } else {
            None
        }
    }

    fn parse_route_attrs(&mut self) -> (Option<String>, Option<String>) {
        let mut render = None;
        let mut presentation = None;
        loop {
            if self.peek().kind == TokenKind::Ident
                && self.peek().text == "render"
                && self.peek_at(1).kind == TokenKind::Eq
            {
                let span = self.bump().span;
                self.bump(); // `=`
                let val = self.expect_ident("`build` or `request`");
                if render.is_some() {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        "duplicate `render=` route attribute",
                        span,
                    ));
                }
                if !matches!(val.as_str(), "build" | "request" | "client") {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        format!("invalid `render={val}`; expected `build`, `request`, or `client`"),
                        span,
                    ));
                }
                render = Some(val);
            } else if self.peek().kind == TokenKind::Ident
                && self.peek().text == "presentation"
                && self.peek_at(1).kind == TokenKind::Eq
            {
                let span = self.bump().span;
                self.bump(); // `=`
                let val = self.expect_ident("`push`, `modal`, `sheet`, or `split`");
                if presentation.is_some() {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        "duplicate `presentation=` route attribute",
                        span,
                    ));
                }
                if !matches!(val.as_str(), "push" | "modal" | "sheet" | "split") {
                    self.diags.push(SlateDiag::new(
                        "S007",
                        format!("invalid `presentation={val}`"),
                        span,
                    ));
                }
                presentation = Some(val);
            } else {
                break;
            }
        }
        (render, presentation)
    }

    pub(crate) fn parse_api_decl(&mut self) -> Option<ApiDecl> {
        let span = self.bump().span; // `api`
        let name = self.expect_ident("api name");
        self.expect(TokenKind::Colon, "`:` after api header");
        self.skip_newlines();
        let mut url = String::new();
        let mut method = "GET".to_string();
        let mut headers = Vec::new();
        let mut body_json = false;
        let mut sources = Vec::new();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented api body after `:`",
                self.peek().span,
            ));
            return Some(ApiDecl {
                name,
                url,
                method,
                headers,
                body_json,
                sources,
                span,
            });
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
            if self.peek().kind == TokenKind::Ident && self.peek().text == "source" {
                if let Some(s) = self.parse_source_decl_full() {
                    sources.push(s);
                }
            } else if self.eat_kw("url") {
                self.eat(TokenKind::Eq);
                if self.peek().kind == TokenKind::Str {
                    url = self.bump().text;
                }
                self.skip_newlines();
            } else if self.eat_kw("method") {
                self.eat(TokenKind::Eq);
                if self.peek().kind == TokenKind::Str {
                    method = self.bump().text;
                }
                self.skip_newlines();
            } else if self.eat_kw("header") {
                let k = self
                    .expect(TokenKind::Str, "header name string")
                    .map(|t| t.text)
                    .unwrap_or_default();
                let v = self
                    .expect(TokenKind::Str, "header value string")
                    .map(|t| t.text)
                    .unwrap_or_default();
                headers.push((k, v));
                self.skip_newlines();
            } else if self.eat_kw("body") {
                if self.eat_kw("json") {
                    body_json = true;
                } else {
                    let _ = self.parse_expr();
                }
                self.skip_newlines();
            } else {
                self.skip_slashdash();
            }
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        Some(ApiDecl {
            name,
            url,
            method,
            headers,
            body_json,
            sources,
            span,
        })
    }

    pub(crate) fn parse_source_decl_full(&mut self) -> Option<SourceDecl> {
        let start = self.bump().span; // `source`
        let name = self.expect_ident("source name");
        let params = self.parse_typed_params();
        let ret = if self.eat(TokenKind::Arrow) {
            self.parse_type_expr()
        } else {
            TypeExpr::Name("unit".into())
        };
        let mut remote_profile = None;
        if self.eat_kw("as") {
            let _ = self.eat_kw("remote");
            remote_profile = Some(self.expect_ident("remote profile (`X3RS` or `X3WD`)"));
        }
        let mut url = String::new();
        let mut method = "GET".to_string();
        let mut headers = Vec::new();
        let mut body_json = false;
        let mut graphql = None;
        let mut pointer = None;
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if !self.eat(TokenKind::Indent) {
                self.diags.push(SlateDiag::new(
                    "S001",
                    "expected indented source body after `:`",
                    self.peek().span,
                ));
            } else {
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
                    if self.eat_kw("url") {
                        self.eat(TokenKind::Eq);
                        if self.peek().kind == TokenKind::Str {
                            url = self.bump().text;
                        }
                    } else if self.eat_kw("method") {
                        self.eat(TokenKind::Eq);
                        if self.peek().kind == TokenKind::Str {
                            method = self.bump().text;
                        }
                    } else if self.eat_kw("header") {
                        let k = self
                            .expect(TokenKind::Str, "header name")
                            .map(|t| t.text)
                            .unwrap_or_default();
                        let v = self
                            .expect(TokenKind::Str, "header value")
                            .map(|t| t.text)
                            .unwrap_or_default();
                        headers.push((k, v));
                    } else if self.eat_kw("body") {
                        if self.eat_kw("json") {
                            body_json = true;
                        } else {
                            let _ = self.parse_expr();
                        }
                    } else if self.eat_kw("graphql") {
                        self.eat(TokenKind::Eq);
                        if self.peek().kind == TokenKind::Str {
                            graphql = Some(self.bump().text);
                        }
                    } else if self.eat_kw("pointer") {
                        self.eat(TokenKind::Eq);
                        if self.peek().kind == TokenKind::Str {
                            pointer = Some(self.bump().text);
                        }
                    } else if self.eat_kw("as") {
                        let _ = self.eat_kw("remote");
                        remote_profile = Some(self.expect_ident("remote profile"));
                    } else {
                        self.skip_slashdash();
                    }
                    self.skip_newlines();
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        }
        self.skip_newlines();
        Some(SourceDecl {
            name,
            params,
            ret,
            url,
            method,
            headers,
            body_json,
            graphql,
            pointer,
            remote_profile,
            span: start,
        })
    }

    pub(crate) fn parse_enum_decl(&mut self, exported: bool) -> Option<EnumDecl> {
        let span = self.bump().span; // `enum`
        let name = self.expect_ident("enum name");
        if self.peek().kind == TokenKind::Colon {
            let tok = self.bump();
            self.diags.push(
                SlateDiag::new(
                    "S010",
                    "enum declarations use `enum Name = A | B`, not `enum Name:`",
                    tok.span,
                )
                .with_fix("replace `:` with `=` and separate variants with `|`"),
            );
            self.skip_slashdash();
            return None;
        }
        self.expect(TokenKind::Eq, "`=`");
        let variants = self.parse_sum_variants();
        self.skip_newlines();
        Some(EnumDecl {
            exported,
            name,
            variants,
            span,
        })
    }

    pub(crate) fn parse_sum_variants(&mut self) -> Vec<SumVariant> {
        let mut variants = Vec::new();
        if self.peek().kind == TokenKind::Newline {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    let before = self.pos;
                    self.eat(TokenKind::Pipe);
                    variants.push(self.parse_one_variant());
                    while self.eat(TokenKind::Pipe) {
                        variants.push(self.parse_one_variant());
                    }
                    self.skip_newlines();
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
            return variants;
        }
        self.eat(TokenKind::Pipe);
        variants.push(self.parse_one_variant());
        while self.eat(TokenKind::Pipe) {
            variants.push(self.parse_one_variant());
        }
        variants
    }

    fn parse_one_variant(&mut self) -> SumVariant {
        if self.peek().kind == TokenKind::Str {
            SumVariant::StringLit(self.bump().text)
        } else {
            let name = self.expect_ident("variant name");
            let params = if self.peek().kind == TokenKind::LParen {
                self.parse_typed_params()
            } else {
                Vec::new()
            };
            SumVariant::Tag { name, params }
        }
    }

    pub(crate) fn parse_collection_decl_full(&mut self) -> Option<CollectionDecl> {
        let start = self.bump().span; // `collection`
        let name = self.expect_ident("collection name");
        let mut row_type = String::new();
        let mut key_field = "id".to_string();
        let mut origin = false;
        let mut order = Vec::new();
        let mut partition_account = false;
        let mut keep_sealed = false;
        // Canonical Slate v1 header: `collection notes: Note key id origin`
        // (and legacy-friendly `collection notes:` block with `row` / `key`).
        if self.eat(TokenKind::Colon) {
            if self.peek().kind == TokenKind::Ident
                && self
                    .peek()
                    .text
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
            {
                row_type = self.bump().text;
                if self.eat_kw("key") {
                    self.eat(TokenKind::Eq);
                    key_field = self.expect_ident("key field");
                }
                if self.eat_kw("origin") {
                    origin = true;
                }
                self.eat(TokenKind::Colon);
            }
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    let before = self.pos;
                    if self.eat_kw("row") || self.eat_kw("of") {
                        self.eat(TokenKind::Eq);
                        row_type = self.expect_ident("row type");
                    } else if self.eat_kw("key") {
                        self.eat(TokenKind::Eq);
                        key_field = self.expect_ident("key field");
                    } else if self.eat_kw("order") {
                        if self.eat(TokenKind::LParen) {
                            while self.peek().kind != TokenKind::RParen
                                && self.peek().kind != TokenKind::Eof
                            {
                                let f = self.expect_ident("order field");
                                let desc = if self.eat_kw("desc") {
                                    true
                                } else {
                                    let _ = self.eat_kw("asc");
                                    false
                                };
                                order.push((f, desc));
                                if !self.eat(TokenKind::Comma) {
                                    break;
                                }
                            }
                            self.expect(TokenKind::RParen, "`)`");
                        }
                    } else if self.eat_kw("partition") {
                        if self.eat_kw("account") {
                            partition_account = true;
                        }
                        if self.eat_kw("keep-sealed") {
                            keep_sealed = true;
                        }
                    } else {
                        self.skip_slashdash();
                    }
                    self.skip_newlines();
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        }
        self.skip_newlines();
        Some(CollectionDecl {
            name,
            row_type,
            key_field,
            origin,
            order,
            partition_account,
            keep_sealed,
            span: start,
        })
    }

    pub(crate) fn parse_fn_decl(&mut self, exported: bool) -> Option<DefDecl> {
        let span = self.bump().span; // `fn`
        let name = self.expect_ident("fn name");
        let params = self.parse_typed_params();
        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let body = if self.eat(TokenKind::Eq) {
            let expr = self.parse_continuation_expr(ExprMode::General);
            let espan = expr.span();
            vec![Stmt::Return {
                expr: Some(expr),
                span: espan,
            }]
        } else {
            self.expect(TokenKind::Colon, "`:` or `=` after `fn` header");
            self.parse_stmt_block()
        };
        Some(DefDecl {
            exported,
            is_fn: true,
            name,
            params,
            ret,
            when_guard: None,
            body,
            span,
        })
    }

    pub(crate) fn parse_tokens_decl(&mut self) -> Vec<(String, Expr, Span)> {
        let _ = self.bump(); // `tokens`
        self.expect(TokenKind::Colon, "`:` after `tokens`");
        self.parse_style_props_block_public()
    }

    pub(crate) fn parse_style_props_block_public(&mut self) -> Vec<(String, Expr, Span)> {
        let mut props = Vec::new();
        self.skip_newlines();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented style properties after `:`",
                self.peek().span,
            ));
            return props;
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
            let pspan = self.peek().span;
            let pname = self.expect_prop_name("style property");
            self.expect(TokenKind::Eq, "`=`");
            let val = self.parse_expr_in(ExprMode::StyleValue);
            props.push((pname, val, pspan));
            self.skip_newlines();
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        props
    }

    pub(crate) fn parse_provide_block(&mut self) -> Vec<(String, Expr, Span)> {
        let _ = self.bump(); // `provide`
        self.expect(TokenKind::Colon, "`:` after `provide`");
        self.skip_newlines();
        let mut out = Vec::new();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented `provide:` block",
                self.peek().span,
            ));
            return out;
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
            let pspan = self.peek().span;
            let pname = self.expect_ident("provided key");
            let expr = if self.eat(TokenKind::Eq) {
                self.parse_continuation_expr(ExprMode::General)
            } else {
                self.skip_newlines();
                Expr::Ident(pname.clone(), pspan)
            };
            out.push((pname, expr, pspan));
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        out
    }

    pub(crate) fn parse_inject_block(&mut self) -> Vec<(String, TypeExpr, Span)> {
        let _ = self.bump(); // `inject`
        self.expect(TokenKind::Colon, "`:` after `inject`");
        self.skip_newlines();
        let mut out = Vec::new();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented `inject:` block",
                self.peek().span,
            ));
            return out;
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
            let ispan = self.peek().span;
            let iname = self.expect_ident("injected binding");
            self.expect(TokenKind::Colon, "`:`");
            let ty = self.parse_type_expr();
            self.skip_newlines();
            out.push((iname, ty, ispan));
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        out
    }

    pub(crate) fn parse_task_decl(&mut self) -> Option<TaskDecl> {
        let span = self.bump().span; // `task`
        let name = self.expect_ident("task name");
        let mut mount = false;
        let mut when_gate = None;
        let mut key = None;
        loop {
            if self.eat_kw("mount") {
                mount = true;
            } else if self.eat_kw("when") {
                when_gate = Some(self.parse_expr());
            } else if self.eat_kw("key") {
                let key_end = self.tokens[self.pos - 1].span.end;
                if !self.eat(TokenKind::Eq) {
                    let next_span = self.peek().span;
                    self.diags.push(
                        SlateDiag::new("S016", "expected `=` after `key` (`key=...`)", next_span)
                            .with_fix("write `key=...`")
                            .with_machine_fix(
                                "Insert `=` after `key`",
                                key_end,
                                next_span.start,
                                "=",
                            ),
                    );
                }
                key = Some(self.parse_expr());
            } else {
                break;
            }
        }
        self.expect(TokenKind::Colon, "`:` after task header");
        self.skip_newlines();
        let mut stmts = Vec::new();
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented `task:` block",
                self.peek().span,
            ));
            return Some(TaskDecl {
                name,
                mount,
                when_gate,
                key,
                stmts,
                span,
            });
        }
        while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Dedent {
                break;
            }
            let before = self.pos;
            let sspan = self.peek().span;
            let verb = self.expect_ident("task statement (`after`, `every`, `mount`)");
            let args = self.parse_call_args();
            self.skip_newlines();
            stmts.push((verb, args, sspan));
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        Some(TaskDecl {
            name,
            mount,
            when_gate,
            key,
            stmts,
            span,
        })
    }

    pub(crate) fn parse_preview_decl(&mut self) -> PreviewDecl {
        let span = self.bump().span; // `preview`
        let name = if self.peek().kind == TokenKind::Str {
            self.bump().text
        } else {
            String::new()
        };
        let options = if self.peek().kind == TokenKind::LParen {
            self.parse_view_attr_list(false)
        } else {
            Vec::new()
        };
        self.expect(TokenKind::Colon, "`:` after preview header");
        let mut provides = Vec::new();
        let mut body = Vec::new();
        if self.expect_indented_block_start("preview body") {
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
                if self.peek().kind == TokenKind::Ident
                    && self.peek().text == "provide"
                    && self.peek_at(1).kind == TokenKind::Colon
                {
                    provides.extend(self.parse_provide_block());
                } else {
                    body.push(self.parse_view_node());
                }
                if self.pos == before {
                    self.bump();
                }
            }
            self.eat(TokenKind::Dedent);
        }
        PreviewDecl {
            name,
            options,
            provides,
            body,
            span,
        }
    }

    pub(crate) fn parse_refinement_pred(&mut self) -> RefinementPred {
        if self.eat(TokenKind::Bang) {
            let _ = self.expect_ident("`isEmpty`");
            return RefinementPred::NotEmpty;
        }
        if self.peek().kind == TokenKind::Ident
            && self.peek().text == "length"
            && self.peek_at(1).kind == TokenKind::Le
        {
            self.bump(); // `length`
            self.bump(); // `<=`
            let max = self
                .expect(TokenKind::Int, "maximum list length integer")
                .and_then(|t| t.text.parse::<u32>().ok())
                .unwrap_or(0);
            return RefinementPred::MaxLength(max);
        }
        let lo = self.parse_bound_token();
        self.expect(TokenKind::DotDot, "`..` in refinement range");
        let hi = self.parse_bound_token();
        RefinementPred::Range(lo, hi)
    }

    fn parse_bound_token(&mut self) -> String {
        let neg = self.eat(TokenKind::Minus);
        let tok = self.bump();
        if neg {
            format!("-{}", tok.text)
        } else {
            tok.text
        }
    }
}
