//! Contract Slate top-level and component declaration parser (`LLP 1225.000` D1).

use crate::cst::*;
use contract_hir_api::{ModuleId, Span};

pub(crate) fn parse_tokens(
    module: ModuleId,
    tokens: Vec<Token>,
) -> Result<SlateModule, Vec<SlateDiag>> {
    let mut parser = Parser {
        module,
        tokens,
        pos: 0,
        diags: Vec::new(),
    };
    let parsed = parser.parse_module();
    if !parser.diags.is_empty() {
        return Err(parser.diags);
    }
    Ok(parsed)
}

pub(crate) struct Parser {
    pub(crate) module: ModuleId,
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    pub(crate) diags: Vec<SlateDiag>,
}

impl Parser {
    pub(crate) fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    pub(crate) fn peek_at(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    pub(crate) fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(crate) fn eat(&mut self, kind: TokenKind) -> bool {
        if self.peek().kind == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    pub(crate) fn eat_kw(&mut self, kw: &str) -> bool {
        if self.peek().kind == TokenKind::Ident && self.peek().text == kw {
            self.bump();
            true
        } else {
            false
        }
    }

    pub(crate) fn expect(&mut self, kind: TokenKind, what: &str) -> Option<Token> {
        if self.peek().kind == kind {
            Some(self.bump())
        } else {
            let tok = self.peek().clone();
            self.diags.push(SlateDiag::new(
                "S007",
                format!("expected {what}, found `{}`", tok.text),
                tok.span,
            ));
            None
        }
    }

    pub(crate) fn expect_ident(&mut self, what: &str) -> String {
        if self.peek().kind == TokenKind::Ident {
            self.bump().text
        } else {
            let tok = self.peek().clone();
            self.diags.push(SlateDiag::new(
                "S007",
                format!("expected {what}, found `{}`", tok.text),
                tok.span,
            ));
            String::new()
        }
    }

    pub(crate) fn skip_newlines(&mut self) {
        while self.eat(TokenKind::Newline) {}
    }

    /// Discard one `/-`-commented item and any indented block beneath it cleanly
    /// (ensuring `/- text(?)` never leaks hole errors!).
    pub(crate) fn skip_slashdash(&mut self) {
        while !matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) {
            self.bump();
        }
        self.skip_newlines();
        if self.eat(TokenKind::Indent) {
            let mut depth = 1usize;
            while depth > 0 && self.peek().kind != TokenKind::Eof {
                match self.bump().kind {
                    TokenKind::Indent => depth += 1,
                    TokenKind::Dedent => depth -= 1,
                    _ => {}
                }
            }
        }
    }

    fn parse_module(&mut self) -> SlateModule {
        let mut m = SlateModule {
            module: self.module,
            uses: Vec::new(),
            types: Vec::new(),
            sources: Vec::new(),
            collections: Vec::new(),
            styles: Vec::new(),
            pure_fns: Vec::new(),
            components: Vec::new(),
            asserts: Vec::new(),
            previews: Vec::new(),
        };
        loop {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Eof {
                break;
            }
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            let exported = self.eat_kw("export");
            let kw = self.peek().text.clone();
            match kw.as_str() {
                "use" => {
                    if let Some(u) = self.parse_use() {
                        m.uses.push(u);
                    }
                }
                "type" => {
                    if let Some(t) = self.parse_type_decl(exported) {
                        m.types.push(t);
                    }
                }
                "source" => {
                    if let Some(s) = self.parse_source_decl() {
                        m.sources.push(s);
                    }
                }
                "collection" => {
                    if let Some(c) = self.parse_collection_decl() {
                        m.collections.push(c);
                    }
                }
                "style" => {
                    if let Some(st) = self.parse_style_decl() {
                        m.styles.push(st);
                    }
                }
                "def" => {
                    if let Some(d) = self.parse_def_decl(exported) {
                        m.pure_fns.push(d);
                    }
                }
                "component" => {
                    if let Some(c) = self.parse_component_decl(exported) {
                        m.components.push(c);
                    }
                }
                "assert" => {
                    let span = self.bump().span;
                    let expr = self.parse_expr();
                    self.skip_newlines();
                    m.asserts.push(AssertDecl { expr, span });
                }
                "preview" => {
                    let span = self.bump().span;
                    let name = if self.peek().kind == TokenKind::Str {
                        self.bump().text
                    } else {
                        String::new()
                    };
                    self.skip_slashdash();
                    m.previews.push(PreviewDecl { name, span });
                }
                _ => {
                    let tok = self.bump();
                    self.diags.push(SlateDiag::new(
                        "S012",
                        format!("unexpected top-level item `{}`", tok.text),
                        tok.span,
                    ));
                    self.skip_slashdash();
                }
            }
        }
        m
    }

    fn parse_use(&mut self) -> Option<UseDecl> {
        let start = self.bump().span;
        let mut names = Vec::new();
        if self.eat(TokenKind::LBrace) {
            while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                names.push(self.expect_ident("imported symbol"));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RBrace, "`}`");
        } else {
            names.push(self.expect_ident("imported symbol"));
        }
        if !self.eat_kw("from") {
            let tok = self.peek().clone();
            self.diags
                .push(SlateDiag::new("S007", "expected `from` in `use`", tok.span));
        }
        let path = self
            .expect(TokenKind::Str, "module path string")
            .map(|t| t.text)
            .unwrap_or_default();
        self.skip_newlines();
        Some(UseDecl {
            names,
            path,
            span: start,
        })
    }

    fn parse_type_decl(&mut self, exported: bool) -> Option<TypeDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("type name");
        if self.peek().kind == TokenKind::Colon {
            let tok = self.bump();
            self.diags.push(
                SlateDiag::new(
                    "S010",
                    "type declarations use `type Name = { ... }`, not indented `type Name:`",
                    tok.span,
                )
                .with_fix("replace `:` with `=` and wrap record fields in `{ ... }`"),
            );
            self.skip_slashdash();
            return None;
        }
        self.expect(TokenKind::Eq, "`=`");
        let body = self.parse_type_expr();
        self.skip_newlines();
        Some(TypeDecl {
            exported,
            name,
            body,
            span: start,
        })
    }

    pub(crate) fn parse_type_expr(&mut self) -> TypeExpr {
        let base = if self.eat(TokenKind::LBrace) {
            let mut fields = Vec::new();
            while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                let fname = self.expect_ident("record field name");
                if self.peek().kind == TokenKind::Eq {
                    let tok = self.bump();
                    self.diags.push(
                        SlateDiag::new("S010", "record type fields use `:`, not `=`", tok.span)
                            .with_fix("replace `=` with `:`"),
                    );
                } else {
                    self.expect(TokenKind::Colon, "`:`");
                }
                let fty = self.parse_type_expr();
                fields.push((fname, fty));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RBrace, "`}`");
            TypeExpr::Record(fields)
        } else if self.eat_kw("event") {
            let mut params = Vec::new();
            if self.eat(TokenKind::LParen) {
                while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                    params.push(self.parse_type_expr());
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "`)`");
            }
            TypeExpr::Event(params)
        } else {
            let name = self.expect_ident("type name");
            if (name == "List" || name == "list") && self.eat(TokenKind::Lt) {
                let inner = self.parse_type_expr();
                self.expect(TokenKind::Gt, "`>`");
                TypeExpr::List(Box::new(inner))
            } else if (name == "Id" || name == "id") && self.eat(TokenKind::Lt) {
                let brand = self.expect_ident("id brand");
                self.expect(TokenKind::Gt, "`>`");
                TypeExpr::Id(brand)
            } else {
                TypeExpr::Name(name)
            }
        };
        if self.eat(TokenKind::Question) {
            TypeExpr::Option(Box::new(base))
        } else if self.eat(TokenKind::LBracket) {
            self.expect(TokenKind::RBracket, "`]`");
            TypeExpr::List(Box::new(base))
        } else {
            base
        }
    }

    fn parse_source_decl(&mut self) -> Option<SourceDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("source name");
        let params = self.parse_typed_params();
        let ret = if self.eat(TokenKind::Arrow) {
            self.parse_type_expr()
        } else {
            TypeExpr::Name("unit".into())
        };
        let mut url = String::new();
        let mut method = "GET".to_string();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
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
                    } else {
                        self.skip_slashdash();
                    }
                    self.skip_newlines();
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
            span: start,
        })
    }

    fn parse_collection_decl(&mut self) -> Option<CollectionDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("collection name");
        let mut row_type = String::new();
        let mut key_field = "id".to_string();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    if self.eat_kw("row") || self.eat_kw("of") {
                        self.eat(TokenKind::Eq);
                        row_type = self.expect_ident("row type");
                    } else if self.eat_kw("key") {
                        self.eat(TokenKind::Eq);
                        key_field = self.expect_ident("key field");
                    } else {
                        self.skip_slashdash();
                    }
                    self.skip_newlines();
                }
                self.eat(TokenKind::Dedent);
            }
        }
        self.skip_newlines();
        Some(CollectionDecl {
            name,
            row_type,
            key_field,
            span: start,
        })
    }

    fn parse_style_decl(&mut self) -> Option<StyleDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("style name");
        let extends = if self.eat_kw("extends") {
            Some(self.expect_ident("base style name"))
        } else {
            None
        };
        let mut props = Vec::new();
        let mut states = Vec::new();
        let mut when_blocks = Vec::new();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    if self.eat(TokenKind::SlashDash) {
                        self.skip_slashdash();
                        continue;
                    }
                    if self.eat_kw("when") {
                        let cond = self.parse_expr();
                        self.expect(TokenKind::Colon, "`:`");
                        let block = self.parse_style_props_block();
                        when_blocks.push((cond, block));
                    } else if matches!(
                        self.peek().text.as_str(),
                        "hover" | "focus" | "pressed" | "disabled"
                    ) && self.peek_at(1).kind == TokenKind::Colon
                    {
                        let st = self.bump().text;
                        self.bump(); // `:`
                        let block = self.parse_style_props_block();
                        states.push((st, block));
                    } else {
                        let pspan = self.peek().span;
                        let pname = self.expect_ident("style property");
                        self.expect(TokenKind::Eq, "`=`");
                        let val = self.parse_expr();
                        props.push((pname, val, pspan));
                        self.skip_newlines();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        }
        Some(StyleDecl {
            name,
            extends,
            props,
            states,
            when_blocks,
            span: start,
        })
    }

    fn parse_style_props_block(&mut self) -> Vec<(String, Expr, Span)> {
        let mut props = Vec::new();
        self.skip_newlines();
        if self.eat(TokenKind::Indent) {
            while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                self.skip_newlines();
                if self.peek().kind == TokenKind::Dedent {
                    break;
                }
                let pspan = self.peek().span;
                let pname = self.expect_ident("style property");
                self.expect(TokenKind::Eq, "`=`");
                let val = self.parse_expr();
                props.push((pname, val, pspan));
                self.skip_newlines();
            }
            self.eat(TokenKind::Dedent);
        }
        props
    }

    pub(crate) fn parse_typed_params(&mut self) -> Vec<(String, TypeExpr)> {
        let mut params = Vec::new();
        if !self.eat(TokenKind::LParen) {
            return params;
        }
        while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
            let name = self.expect_ident("parameter name");
            let ty = if self.eat(TokenKind::Colon) {
                self.parse_type_expr()
            } else {
                TypeExpr::Name("string".into())
            };
            params.push((name, ty));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "`)`");
        params
    }

    fn parse_component_decl(&mut self, exported: bool) -> Option<ComponentDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("component name");
        let mut props = Vec::new();
        if self.eat(TokenKind::LParen) {
            while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                let pspan = self.peek().span;
                let pname = self.expect_ident("prop name");
                self.expect(TokenKind::Colon, "`:`");
                let ty = self.parse_type_expr();
                let default = if self.eat(TokenKind::Eq) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                props.push(PropParam {
                    name: pname,
                    ty,
                    default,
                    span: pspan,
                });
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`");
        }
        self.expect(TokenKind::Colon, "`:` after component header");
        self.skip_newlines();
        let mut decl = ComponentDecl {
            exported,
            name,
            props,
            states: Vec::new(),
            derives: Vec::new(),
            loads: Vec::new(),
            sends: Vec::new(),
            defs: Vec::new(),
            ons: Vec::new(),
            fragments: Vec::new(),
            styles: Vec::new(),
            view: Vec::new(),
            span: start,
        };
        if !self.eat(TokenKind::Indent) {
            self.diags.push(SlateDiag::new(
                "S001",
                "expected indented component body after `:`",
                self.peek().span,
            ));
            return Some(decl);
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
            let kw = self.peek().text.clone();
            match kw.as_str() {
                "state" | "url" | "entry" | "device" | "secret" | "session" => {
                    let home = match kw.as_str() {
                        "state" => StateHome::State,
                        "url" => StateHome::Url,
                        "entry" => StateHome::Entry,
                        "device" => StateHome::Device,
                        "secret" => StateHome::Secret,
                        _ => StateHome::Session,
                    };
                    let sspan = self.bump().span;
                    let sname = self.expect_ident("state name");
                    let ty = if self.eat(TokenKind::Colon) {
                        Some(self.parse_type_expr())
                    } else {
                        None
                    };
                    self.expect(TokenKind::Eq, "`=`");
                    let init = self.parse_expr();
                    self.skip_newlines();
                    decl.states.push(StateDecl {
                        home,
                        name: sname,
                        ty,
                        init,
                        persist: home == StateHome::Device,
                        span: sspan,
                    });
                }
                "derive" => {
                    let dspan = self.bump().span;
                    let dname = self.expect_ident("derive name");
                    let ty = if self.eat(TokenKind::Colon) {
                        Some(self.parse_type_expr())
                    } else {
                        None
                    };
                    self.expect(TokenKind::Eq, "`=`");
                    let expr = self.parse_expr();
                    self.skip_newlines();
                    decl.derives.push(DeriveDecl {
                        name: dname,
                        ty,
                        expr,
                        span: dspan,
                    });
                }
                "load" => {
                    let lspan = self.bump().span;
                    let lname = self.expect_ident("load name");
                    self.expect(TokenKind::Eq, "`=`");
                    let mut source = self.expect_ident("source name");
                    if self.eat(TokenKind::Dot) {
                        let method = self.expect_ident("source method");
                        source = format!("{source}.{method}");
                    }
                    let args = self.parse_call_args();
                    let when_gate = if self.eat_kw("when") {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    self.skip_newlines();
                    decl.loads.push(LoadDecl {
                        name: lname,
                        source,
                        args,
                        when_gate,
                        span: lspan,
                    });
                }
                "send" => {
                    if let Some(s) = self.parse_send_decl() {
                        decl.sends.push(s);
                    }
                }
                "def" => {
                    if let Some(d) = self.parse_def_decl(false) {
                        decl.defs.push(d);
                    }
                }
                "on" => {
                    if let Some(o) = self.parse_on_decl() {
                        decl.ons.push(o);
                    }
                }
                "fragment" => {
                    let fspan = self.bump().span;
                    let fname = self.expect_ident("fragment name");
                    let params = self.parse_typed_params();
                    self.expect(TokenKind::Colon, "`:`");
                    let view = self.parse_view_block();
                    decl.fragments.push(FragmentDecl {
                        name: fname,
                        params,
                        view,
                        span: fspan,
                    });
                }
                "style" => {
                    if let Some(st) = self.parse_style_decl() {
                        decl.styles.push(st);
                    }
                }
                "view" => {
                    self.bump();
                    self.expect(TokenKind::Colon, "`:` after `view`");
                    decl.view = self.parse_view_block();
                }
                _ => {
                    let tok = self.bump();
                    self.diags.push(SlateDiag::new(
                        "S012",
                        format!("unexpected component member `{}`", tok.text),
                        tok.span,
                    ));
                    self.skip_slashdash();
                }
            }
        }
        self.eat(TokenKind::Dedent);
        Some(decl)
    }

    fn parse_send_decl(&mut self) -> Option<SendDecl> {
        let span = self.bump().span;
        let name = self.expect_ident("send name");
        let params = self.parse_typed_params();
        self.expect(TokenKind::Eq, "`=`");
        let mut source = self.expect_ident("source name");
        if self.eat(TokenKind::Dot) {
            let method = self.expect_ident("source method");
            source = format!("{source}.{method}");
        }
        let args = self.parse_call_args();
        let mut policy = SendPolicyKind::Exclusive;
        let mut refreshes = Vec::new();
        loop {
            if self.eat_kw("exclusive") {
                policy = SendPolicyKind::Exclusive;
            } else if self.eat_kw("latest") {
                policy = SendPolicyKind::Latest;
            } else if self.eat_kw("queue") {
                let mut cap = 1u8;
                if self.eat(TokenKind::LParen) {
                    while self.peek().kind != TokenKind::RParen
                        && self.peek().kind != TokenKind::Eof
                    {
                        if self.eat_kw("cap") {
                            self.eat(TokenKind::Eq);
                            if self.peek().kind == TokenKind::Int {
                                cap = self.bump().text.parse::<u8>().unwrap_or(1);
                            }
                        } else {
                            self.bump();
                        }
                        self.eat(TokenKind::Comma);
                    }
                    self.expect(TokenKind::RParen, "`)`");
                }
                policy = SendPolicyKind::Queue(cap);
            } else if self.eat_kw("refreshes") {
                loop {
                    refreshes.push(self.expect_ident("refreshed load name"));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        let mut optimistic = Vec::new();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if self.eat(TokenKind::Indent) {
                while self.peek().kind != TokenKind::Dedent && self.peek().kind != TokenKind::Eof {
                    self.skip_newlines();
                    if self.peek().kind == TokenKind::Dedent {
                        break;
                    }
                    if self.eat_kw("optimistic") {
                        self.expect(TokenKind::Colon, "`:`");
                        self.skip_newlines();
                        if self.eat(TokenKind::Indent) {
                            while self.peek().kind != TokenKind::Dedent
                                && self.peek().kind != TokenKind::Eof
                            {
                                self.skip_newlines();
                                if self.peek().kind == TokenKind::Dedent {
                                    break;
                                }
                                let ospan = self.peek().span;
                                let target = self.expect_ident("optimistic slot");
                                self.expect(TokenKind::Eq, "`=`");
                                let expr = self.parse_expr();
                                optimistic.push((target, expr, ospan));
                                self.skip_newlines();
                            }
                            self.eat(TokenKind::Dedent);
                        }
                    } else {
                        self.skip_slashdash();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        }
        self.skip_newlines();
        Some(SendDecl {
            name,
            params,
            source,
            args,
            policy,
            refreshes,
            optimistic,
            span,
        })
    }

    fn parse_def_decl(&mut self, exported: bool) -> Option<DefDecl> {
        let span = self.bump().span;
        let name = self.expect_ident("def name");
        let params = self.parse_typed_params();
        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let when_guard = if self.eat_kw("when") {
            Some(self.parse_expr())
        } else {
            None
        };
        self.expect(TokenKind::Colon, "`:` after def header");
        let body = self.parse_stmt_block();
        Some(DefDecl {
            exported,
            name,
            params,
            ret,
            when_guard,
            body,
            span,
        })
    }

    fn parse_on_decl(&mut self) -> Option<OnDecl> {
        let span = self.bump().span;
        let first = self.expect_ident("on target");
        let (target, kind) = if self.eat(TokenKind::Dot) {
            (first, self.expect_ident("settlement kind"))
        } else {
            (String::new(), first)
        };
        let param = if self.eat(TokenKind::LParen) {
            let p = self.expect_ident("on param");
            self.expect(TokenKind::RParen, "`)`");
            Some(p)
        } else {
            None
        };
        self.expect(TokenKind::Colon, "`:` after on header");
        let body = self.parse_stmt_block();
        Some(OnDecl {
            target,
            kind,
            param,
            body,
            span,
        })
    }
}
