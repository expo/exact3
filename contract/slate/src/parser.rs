//! Contract Slate top-level and component declaration parser (`LLP 1225.000` D1).

use crate::cst::*;
use contract_hir_api::{ModuleId, Span};
use std::collections::BTreeSet;

/// Grammatical expression mode enforcing purely lexical `#hex` vs `#id` disambiguation
/// (`LLP 1229.001` D1.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExprMode {
    /// General expression: raw `#word` is refused (`S013`, use `Color("#...")`).
    General,
    /// Style-value position (`style:`, `tokens:`, presentation prop): `#hex` and units admitted.
    StyleValue,
    /// Anchor-typed prop (`aria-describedby`, `aria-labelledby`, `aria-controls`, `for`):
    /// `#id` (`HashWord`) admitted directly and inside `? :` / `??`.
    AnchorProp,
}

pub(crate) fn parse_tokens_recovering(
    module: ModuleId,
    src: &str,
    tokens: Vec<Token>,
) -> (SlateModule, Vec<SlateDiag>, BTreeSet<u32>, BTreeSet<u32>) {
    let mut parser = Parser {
        module,
        src,
        tokens,
        pos: 0,
        diags: Vec::new(),
        ternary_questions: BTreeSet::new(),
        ternary_colons: BTreeSet::new(),
    };
    let parsed = parser.parse_module();
    (
        parsed,
        parser.diags,
        parser.ternary_questions,
        parser.ternary_colons,
    )
}

pub(crate) struct Parser<'a> {
    pub(crate) module: ModuleId,
    pub(crate) src: &'a str,
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    pub(crate) diags: Vec<SlateDiag>,
    pub(crate) ternary_questions: BTreeSet<u32>,
    pub(crate) ternary_colons: BTreeSet<u32>,
}

impl Parser<'_> {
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

    /// Parse a CSS/view property name, including vendor-prefixed names such as `-exact-tint-color`.
    pub(crate) fn expect_prop_name(&mut self, what: &str) -> String {
        if self.peek().kind == TokenKind::Minus
            && self.peek_at(1).kind == TokenKind::Ident
            && !self.peek_at(1).spaced
        {
            self.bump();
            format!("-{}", self.bump().text)
        } else {
            self.expect_ident(what)
        }
    }

    pub(crate) fn skip_newlines(&mut self) {
        while self.eat(TokenKind::Newline) {}
    }

    /// Discard one `/-`-commented item and any indented block beneath it cleanly
    /// (ensuring `/- text(?)` never leaks hole errors!), returning the end byte of
    /// the last non-synthetic token skipped.
    pub(crate) fn skip_slashdash(&mut self) -> u32 {
        let mut last_end = self.peek().span.start;
        while !matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) {
            let tok = self.bump();
            last_end = tok.span.end;
        }
        self.skip_newlines();
        if self.eat(TokenKind::Indent) {
            let mut depth = 1usize;
            while depth > 0 && self.peek().kind != TokenKind::Eof {
                let tok = self.bump();
                match tok.kind {
                    TokenKind::Indent => depth += 1,
                    TokenKind::Dedent => depth -= 1,
                    TokenKind::Newline | TokenKind::Eof => {}
                    _ => last_end = tok.span.end,
                }
            }
        }
        last_end
    }

    fn parse_module(&mut self) -> SlateModule {
        let mut m = SlateModule {
            module: self.module,
            uses: Vec::new(),
            types: Vec::new(),
            enums: Vec::new(),
            routes: Vec::new(),
            apis: Vec::new(),
            sources: Vec::new(),
            collections: Vec::new(),
            styles: Vec::new(),
            tokens: Vec::new(),
            theme: Vec::new(),
            pure_fns: Vec::new(),
            components: Vec::new(),
            asserts: Vec::new(),
            previews: Vec::new(),
            tests: Vec::new(),
            properties: Vec::new(),
            opaque_blocks: Vec::new(),
        };
        loop {
            self.skip_newlines();
            if self.peek().kind == TokenKind::Eof {
                break;
            }
            let loop_start = self.pos;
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
                "enum" => {
                    if let Some(e) = self.parse_enum_decl(exported) {
                        m.enums.push(e);
                    }
                }
                "routes" => {
                    if let Some(r) = self.parse_routes_decl() {
                        m.routes.push(r);
                    }
                }
                "api" => {
                    if let Some(a) = self.parse_api_decl() {
                        m.apis.push(a);
                    }
                }
                "source" => {
                    if let Some(s) = self.parse_source_decl_full() {
                        m.sources.push(s);
                    }
                }
                "collection" => {
                    if let Some(c) = self.parse_collection_decl_full() {
                        m.collections.push(c);
                    }
                }
                "style" => {
                    if let Some(st) = self.parse_style_decl(exported) {
                        m.styles.push(st);
                    }
                }
                "tokens" => {
                    m.tokens.extend(self.parse_tokens_decl());
                }
                "fn" => {
                    if let Some(f) = self.parse_fn_decl(exported) {
                        m.pure_fns.push(f);
                    }
                }
                "def" => {
                    let span = self.peek().span;
                    // Check whether line has `->` or `=` before newline/EOF (pure fn shape).
                    let mut looks_pure = false;
                    let mut k = 1usize;
                    while !matches!(
                        self.peek_at(k).kind,
                        TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent
                    ) {
                        if matches!(self.peek_at(k).kind, TokenKind::Arrow | TokenKind::Eq) {
                            looks_pure = true;
                            break;
                        }
                        k += 1;
                    }
                    let mut diag = SlateDiag::new(
                        "S014",
                        "top-level pure functions use `fn`, not `def` (`def` is for effectful component handlers)",
                        span,
                    )
                    .with_fix("replace `def` with `fn`");
                    if looks_pure {
                        diag = diag.with_machine_fix(
                            "Replace top-level `def` with `fn`",
                            span.start,
                            span.end,
                            "fn",
                        );
                    } else {
                        diag = diag.with_possible_fix(
                            "Replace top-level `def` with `fn`",
                            span.start,
                            span.end,
                            "fn",
                        );
                    }
                    self.diags.push(diag);
                    self.skip_slashdash();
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
                    m.previews.push(self.parse_preview_decl());
                }
                "test" => {
                    let span = self.bump().span;
                    let name = if self.peek().kind == TokenKind::Str {
                        self.bump().text
                    } else {
                        String::new()
                    };
                    let end = self.skip_slashdash().max(span.end);
                    m.tests.push(TestDecl {
                        name,
                        raw_span: Span::new(self.module, span.start, end),
                        span,
                    });
                }
                "theme" => {
                    m.theme.extend(self.parse_tokens_decl());
                }
                "always" | "never" | "after" => {
                    let span = self.peek().span;
                    let kind = self.bump().text;
                    let end = self.skip_slashdash().max(span.end);
                    m.properties.push(PropertyDecl {
                        kind,
                        raw_span: Span::new(self.module, span.start, end),
                        span,
                    });
                }
                "font" | "sound" | "keyframes" | "color-profile" | "atom" | "decoration" => {
                    let start = self.peek().span.start;
                    let end = self.skip_slashdash().max(start);
                    m.opaque_blocks.push(Span::new(self.module, start, end));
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
            if self.pos == loop_start && self.peek().kind != TokenKind::Eof {
                self.bump();
            }
        }
        m
    }

    fn parse_use(&mut self) -> Option<UseDecl> {
        let start = self.bump().span;
        let mut names = Vec::new();
        let mut aliases = Vec::new();
        if self.eat(TokenKind::LBrace) {
            while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                let before = self.pos;
                names.push(self.expect_ident("imported symbol"));
                let alias = if self.eat_kw("as") {
                    Some(self.expect_ident("import alias"))
                } else {
                    None
                };
                aliases.push(alias);
                self.eat(TokenKind::Comma);
                if self.pos == before {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "`}`");
        } else {
            loop {
                names.push(self.expect_ident("imported symbol"));
                let alias = if self.eat_kw("as") {
                    Some(self.expect_ident("import alias"))
                } else {
                    None
                };
                aliases.push(alias);
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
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
            aliases,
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
        // Indented sum type (`type Draft =\n  | Clean\n  | Editing(...)`) or inline sum/record/alias.
        let body = if self.peek().kind == TokenKind::Newline {
            let variants = self.parse_sum_variants();
            TypeExpr::Sum(variants)
        } else if self.peek().kind == TokenKind::Pipe {
            TypeExpr::Sum(self.parse_sum_variants())
        } else if self.peek().kind == TokenKind::Str && self.peek_at(1).kind == TokenKind::Pipe {
            TypeExpr::Sum(self.parse_sum_variants())
        } else if self.peek().kind == TokenKind::Ident
            && self
                .peek()
                .text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
            && matches!(self.peek_at(1).kind, TokenKind::Pipe | TokenKind::LParen)
        {
            TypeExpr::Sum(self.parse_sum_variants())
        } else {
            self.parse_type_expr()
        };
        self.skip_newlines();
        Some(TypeDecl {
            exported,
            name,
            body,
            span: start,
        })
    }

    pub(crate) fn parse_type_expr(&mut self) -> TypeExpr {
        let mut ty = if self.eat(TokenKind::LBrace) {
            let mut fields = Vec::new();
            while self.peek().kind != TokenKind::RBrace && self.peek().kind != TokenKind::Eof {
                let before = self.pos;
                let _ = self.eat(TokenKind::FieldNum);
                let fname = self.expect_ident("record field name");
                if self.peek().kind == TokenKind::Eq {
                    let tok = self.bump();
                    self.diags.push(
                        SlateDiag::new("S010", "record type fields use `:`, not `=`", tok.span)
                            .with_fix("replace `=` with `:`")
                            .with_machine_fix(
                                "Replace `=` with `:` in record type field",
                                tok.span.start,
                                tok.span.end,
                                ":",
                            ),
                    );
                } else {
                    self.expect(TokenKind::Colon, "`:`");
                }
                let fty = self.parse_type_expr();
                fields.push((fname, fty));
                self.eat(TokenKind::Comma);
                if self.pos == before {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "`}`");
            TypeExpr::Record(fields)
        } else if self.peek().kind == TokenKind::Str {
            let first = self.bump().text;
            let mut variants = vec![SumVariant::StringLit(first)];
            while self.eat(TokenKind::Pipe) {
                let s = self
                    .expect(TokenKind::Str, "string literal enum variant")
                    .map(|t| t.text)
                    .unwrap_or_default();
                variants.push(SumVariant::StringLit(s));
            }
            TypeExpr::Sum(variants)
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
            let name_tok = self.peek().clone();
            let name = self.expect_ident("type name");
            if self.peek().kind == TokenKind::Dot && self.peek_at(1).text == "id" {
                let dot_span = self.bump().span;
                self.bump(); // `id`
                self.diags.push(
                    SlateDiag::new(
                        "S019",
                        format!("`{name}.id` is retired in Slate v1; use `Id<{name}, string>` or `Id<{name}, int>`"),
                        dot_span,
                    )
                    .with_fix(format!("replace `{name}.id` with `Id<{name}, string>`")),
                );
                TypeExpr::IdCarrier(name, "string".into())
            } else if (name == "List" || name == "list") && self.eat(TokenKind::Lt) {
                let inner = self.parse_type_expr();
                self.expect(TokenKind::Gt, "`>`");
                TypeExpr::List(Box::new(inner))
            } else if (name == "Id" || name == "id") && self.eat(TokenKind::Lt) {
                let brand = self.expect_ident("id brand");
                if self.eat(TokenKind::Comma) {
                    let carrier = self.expect_ident("id carrier (`string` or `int`)");
                    if !matches!(carrier.as_str(), "string" | "int") {
                        self.diags.push(
                            SlateDiag::new(
                                "S019",
                                format!("invalid `Id<{brand}, {carrier}>` carrier; expected `string` or `int`"),
                                name_tok.span,
                            )
                            .with_fix(format!("use `Id<{brand}, string>` or `Id<{brand}, int>`")),
                        );
                    }
                    self.expect(TokenKind::Gt, "`>`");
                    TypeExpr::IdCarrier(brand, carrier)
                } else {
                    self.expect(TokenKind::Gt, "`>`");
                    TypeExpr::Id(brand)
                }
            } else if matches!(name.as_str(), "str" | "boolean") {
                let rep = if name == "str" { "string" } else { "bool" };
                self.diags.push(
                    SlateDiag::new(
                        "S007",
                        format!("type `{name}` is not valid in Contract Slate; use `{rep}`"),
                        name_tok.span,
                    )
                    .with_fix(format!("replace `{name}` with `{rep}`"))
                    .with_machine_fix(
                        format!("Replace `{name}` with `{rep}`"),
                        name_tok.span.start,
                        name_tok.span.end,
                        rep,
                    ),
                );
                TypeExpr::Name(rep.into())
            } else {
                TypeExpr::Name(name)
            }
        };
        loop {
            if self.eat(TokenKind::Question) {
                ty = TypeExpr::Option(Box::new(ty));
            } else if self.eat(TokenKind::LBracket) {
                if self.peek().kind == TokenKind::Int {
                    let max = self.bump().text.parse::<u32>().unwrap_or(0);
                    self.expect(TokenKind::RBracket, "`]`");
                    ty = TypeExpr::BoundedList(Box::new(ty), max);
                } else {
                    self.expect(TokenKind::RBracket, "`]`");
                    ty = TypeExpr::List(Box::new(ty));
                }
            } else {
                break;
            }
        }
        if self.eat_kw("where") {
            let pred = self.parse_refinement_pred();
            if let (TypeExpr::List(inner), RefinementPred::MaxLength(max)) = (&ty, &pred) {
                ty = TypeExpr::BoundedList(inner.clone(), *max);
            } else {
                ty = TypeExpr::Refined(Box::new(ty), pred);
            }
        }
        ty
    }

    fn parse_style_decl(&mut self, exported: bool) -> Option<StyleDecl> {
        let start = self.bump().span;
        let name = self.expect_ident("style name");
        let params = if self.peek().kind == TokenKind::LParen {
            self.parse_typed_params()
        } else {
            Vec::new()
        };
        let extends = if self.eat(TokenKind::Eq) {
            let base = self.expect_ident("base style name");
            if self.peek().kind == TokenKind::LParen {
                let _ = self.parse_call_args();
            }
            let _ = self.eat_kw("with");
            Some(base)
        } else if self.eat_kw("extends") {
            Some(self.expect_ident("base style name"))
        } else {
            None
        };
        let mut props = Vec::new();
        let mut states = Vec::new();
        let mut when_blocks = Vec::new();
        if self.eat(TokenKind::Colon) {
            self.skip_newlines();
            if !self.eat(TokenKind::Indent) {
                self.diags.push(SlateDiag::new(
                    "S001",
                    "expected indented style body after `:`",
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
                    if self.eat_kw("under") {
                        let uspan = self.peek().span;
                        self.diags.push(
                            SlateDiag::new(
                                "S017",
                                "`under ...` is retired in Slate v1; use `when env.scheme == \"dark\":`",
                                uspan,
                            )
                            .with_fix("replace `under scheme=dark` with `when env.scheme == \"dark\":`"),
                        );
                        self.skip_slashdash();
                        continue;
                    }
                    if self.eat_kw("when") {
                        let cond = self.parse_expr();
                        self.expect(TokenKind::Colon, "`:`");
                        let block = self.parse_style_props_block_public();
                        when_blocks.push((cond, block));
                    } else if matches!(
                        self.peek().text.as_str(),
                        "hover"
                            | "focus"
                            | "focus-visible"
                            | "pressed"
                            | "active"
                            | "disabled"
                            | "checked"
                            | "placeholder"
                    ) && self.peek_at(1).kind == TokenKind::Colon
                    {
                        let st = self.bump().text;
                        self.bump(); // `:`
                        let block = self.parse_style_props_block_public();
                        states.push((st, block));
                    } else {
                        let pspan = self.peek().span;
                        let pname = self.expect_prop_name("style property");
                        self.expect(TokenKind::Eq, "`=`");
                        let val = self.parse_expr_in(ExprMode::StyleValue);
                        props.push((pname, val, pspan));
                        self.skip_newlines();
                    }
                    if self.pos == before {
                        self.bump();
                    }
                }
                self.eat(TokenKind::Dedent);
            }
        }
        Some(StyleDecl {
            exported,
            name,
            params,
            extends,
            props,
            states,
            when_blocks,
            span: start,
        })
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
            provides: Vec::new(),
            injects: Vec::new(),
            slots: Vec::new(),
            chrome_entries: Vec::new(),
            tasks: Vec::new(),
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
            let before = self.pos;
            if self.eat(TokenKind::SlashDash) {
                self.skip_slashdash();
                continue;
            }
            let kw = self.peek().text.clone();
            match kw.as_str() {
                "state" | "url" | "entry" | "persist" | "device" | "secret" | "session" => {
                    let sspan = self.bump().span;
                    if kw == "device" {
                        self.diags.push(
                            SlateDiag::new(
                                "S015",
                                "`device` state home is retired in Slate v1; use `persist name key=\"...\": T = init` or `env.*`",
                                sspan,
                            )
                            .with_fix("replace `device` with `persist` and add `key=\"...\"`"),
                        );
                    }
                    let home = match kw.as_str() {
                        "state" => StateHome::State,
                        "url" => StateHome::Url,
                        "entry" => StateHome::Entry,
                        "persist" | "device" => StateHome::Persist,
                        "secret" => StateHome::Secret,
                        _ => StateHome::Session,
                    };
                    let sname = self.expect_ident("state name");
                    let mut key = None;
                    if self.eat_kw("key") {
                        let key_end = self.tokens[self.pos - 1].span.end;
                        if !self.eat(TokenKind::Eq) {
                            let kspan = self.peek().span;
                            self.diags.push(
                                SlateDiag::new("S016", "`key` requires `=` (`key=\"...\"`)", kspan)
                                    .with_fix("insert `=` after `key`")
                                    .with_machine_fix(
                                        "Insert `=` after `key`",
                                        key_end,
                                        kspan.start,
                                        "=",
                                    ),
                            );
                        }
                        if self.peek().kind == TokenKind::Str {
                            key = Some(self.bump().text);
                        }
                    }
                    let ty = if self.eat(TokenKind::Colon) {
                        Some(self.parse_type_expr())
                    } else {
                        None
                    };
                    self.expect(TokenKind::Eq, "`=`");
                    let init = self.parse_continuation_expr(ExprMode::General);
                    decl.states.push(StateDecl {
                        home,
                        name: sname,
                        key,
                        ty,
                        init,
                        persist: home == StateHome::Persist,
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
                    let expr = self.parse_continuation_expr(ExprMode::General);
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
                    let ty = if self.eat(TokenKind::Colon) {
                        Some(self.parse_type_expr())
                    } else {
                        None
                    };
                    self.expect(TokenKind::Eq, "`=`");
                    let mut source = self.expect_ident("source name");
                    if self.eat(TokenKind::Dot) {
                        let method = self.expect_ident("source method");
                        source = format!("{source}.{method}");
                    }
                    let args = self.parse_call_args();
                    let mut for_each = None;
                    let mut when_gate = None;
                    let mut remote_profile = None;
                    let mut fallback = None;
                    let mut keep = false;
                    loop {
                        if self.eat_kw("for") {
                            let item = self.expect_ident("loop item");
                            if !self.eat_kw("in") {
                                self.diags.push(SlateDiag::new(
                                    "S007",
                                    "expected `in` after `for` item in `load`",
                                    self.peek().span,
                                ));
                            }
                            let list = self.parse_expr();
                            for_each = Some((item, list));
                        } else if self.eat_kw("when") {
                            when_gate = Some(self.parse_expr());
                        } else if self.eat_kw("as") {
                            let _ = self.eat_kw("remote");
                            remote_profile = Some(self.expect_ident("remote profile"));
                        } else if self.eat_kw("else") {
                            fallback = Some(self.parse_expr());
                        } else if self.eat_kw("keep") {
                            keep = true;
                        } else {
                            break;
                        }
                    }
                    self.skip_newlines();
                    decl.loads.push(LoadDecl {
                        name: lname,
                        ty,
                        source,
                        args,
                        for_each,
                        when_gate,
                        remote_profile,
                        fallback,
                        keep,
                        span: lspan,
                    });
                }
                "send" => {
                    if let Some(s) = self.parse_send_decl() {
                        decl.sends.push(s);
                    }
                }
                "provide" => {
                    decl.provides.extend(self.parse_provide_block());
                }
                "inject" => {
                    decl.injects.extend(self.parse_inject_block());
                }
                "slot" => {
                    let sspan = self.bump().span;
                    let sname = if self.peek().kind == TokenKind::Ident {
                        Some(self.bump().text)
                    } else {
                        None
                    };
                    self.skip_newlines();
                    decl.slots.push((sname, sspan));
                }
                "chrome" => {
                    decl.chrome_entries.extend(self.parse_provide_block());
                }
                "task" => {
                    if let Some(t) = self.parse_task_decl() {
                        decl.tasks.push(t);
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
                    if let Some(st) = self.parse_style_decl(false) {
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
            if self.pos == before {
                self.bump();
            }
        }
        self.eat(TokenKind::Dedent);
        Some(decl)
    }

    fn parse_send_decl(&mut self) -> Option<SendDecl> {
        let span = self.bump().span;
        let name = self.expect_ident("send name");
        let params = self.parse_typed_params();
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let (source, args) = if self.eat(TokenKind::Eq) {
            let mut src = self.expect_ident("source name");
            if self.eat(TokenKind::Dot) {
                let method = self.expect_ident("source method");
                src = format!("{src}.{method}");
            }
            let call_args = self.parse_call_args();
            (src, call_args)
        } else {
            (String::new(), Vec::new())
        };
        let mut policy = SendPolicyKind::Exclusive;
        let mut queue_key = None;
        let mut refreshes = Vec::new();
        let mut then_action = None;
        loop {
            if self.eat_kw("exclusive") {
                policy = SendPolicyKind::Exclusive;
            } else if self.eat_kw("latest") {
                policy = SendPolicyKind::Latest;
            } else if self.eat_kw("parallel") {
                let mut cap = 64u8;
                if self.eat(TokenKind::LParen) {
                    while self.peek().kind != TokenKind::RParen
                        && self.peek().kind != TokenKind::Eof
                    {
                        if self.eat_kw("cap") {
                            self.expect(TokenKind::Eq, "`=` after `cap`");
                            if self.peek().kind == TokenKind::Int {
                                let cap_tok = self.bump();
                                match cap_tok.text.parse::<u32>() {
                                    Ok(n) if (1..=64).contains(&n) => cap = n as u8,
                                    _ => {
                                        self.diags.push(SlateDiag::new(
                                            "S007",
                                            format!(
                                                "parallel `cap={}` must be in 1..=64",
                                                cap_tok.text
                                            ),
                                            cap_tok.span,
                                        ));
                                    }
                                }
                            } else {
                                let bad = self.bump();
                                self.diags.push(SlateDiag::new(
                                    "S007",
                                    format!(
                                        "parallel `cap` expects an integer in 1..=64, found `{}`",
                                        bad.text
                                    ),
                                    bad.span,
                                ));
                            }
                        } else {
                            let bad = self.bump();
                            self.diags.push(SlateDiag::new(
                                "S007",
                                format!("unexpected option `{}` in `parallel(...)`", bad.text),
                                bad.span,
                            ));
                        }
                        self.eat(TokenKind::Comma);
                    }
                    self.expect(TokenKind::RParen, "`)`");
                }
                policy = SendPolicyKind::Parallel(cap);
            } else if self.eat_kw("queue") {
                let mut cap = 1u8;
                if self.eat(TokenKind::LParen) {
                    while self.peek().kind != TokenKind::RParen
                        && self.peek().kind != TokenKind::Eof
                    {
                        if self.eat_kw("cap") {
                            self.expect(TokenKind::Eq, "`=` after `cap`");
                            if self.peek().kind == TokenKind::Int {
                                let cap_tok = self.bump();
                                match cap_tok.text.parse::<u32>() {
                                    Ok(n) if (1..=16).contains(&n) => cap = n as u8,
                                    _ => {
                                        self.diags.push(SlateDiag::new(
                                            "S007",
                                            format!(
                                                "queue `cap={}` must be in 1..=16",
                                                cap_tok.text
                                            ),
                                            cap_tok.span,
                                        ));
                                    }
                                }
                            } else {
                                let bad = self.bump();
                                self.diags.push(SlateDiag::new(
                                    "S007",
                                    format!(
                                        "queue `cap` expects an integer in 1..=16, found `{}`",
                                        bad.text
                                    ),
                                    bad.span,
                                ));
                            }
                        } else if self.eat_kw("key") {
                            let key_end = self.tokens[self.pos - 1].span.end;
                            if !self.eat(TokenKind::Eq) {
                                let next_span = self.peek().span;
                                self.diags.push(
                                    SlateDiag::new("S016", "`key` requires `=`", next_span)
                                        .with_fix("write `key=...`")
                                        .with_machine_fix(
                                            "Insert `=` after `key`",
                                            key_end,
                                            next_span.start,
                                            "=",
                                        ),
                                );
                            }
                            queue_key = Some(self.parse_expr());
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
            } else if self.eat_kw("then") {
                then_action = Some(self.expect_ident("settlement handler name"));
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
                    let before = self.pos;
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
                                let obefore = self.pos;
                                let ospan = self.peek().span;
                                let target = self.expect_ident("optimistic slot");
                                self.expect(TokenKind::Eq, "`=`");
                                let expr = self.parse_expr();
                                optimistic.push((target, expr, ospan));
                                self.skip_newlines();
                                if self.pos == obefore {
                                    self.bump();
                                }
                            }
                            self.eat(TokenKind::Dedent);
                        }
                    } else if self.eat_kw("refreshes") || self.eat_kw("refresh") {
                        loop {
                            refreshes.push(self.expect_ident("refreshed load name"));
                            if !self.eat(TokenKind::Comma) {
                                break;
                            }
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
            }
        }
        self.skip_newlines();
        Some(SendDecl {
            name,
            params,
            ty,
            source,
            args,
            policy,
            queue_key,
            refreshes,
            then_action,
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
            is_fn: false,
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
        let mut params = Vec::new();
        if self.eat(TokenKind::LParen) {
            while self.peek().kind != TokenKind::RParen && self.peek().kind != TokenKind::Eof {
                params.push(self.expect_ident("on param"));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`");
        }
        self.expect(TokenKind::Colon, "`:` after on header");
        let body = self.parse_stmt_block();
        Some(OnDecl {
            target,
            kind,
            params,
            body,
            span,
        })
    }
}
