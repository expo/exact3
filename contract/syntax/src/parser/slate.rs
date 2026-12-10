//! Contract Slate v1 parser helpers (`LLP 1248` D1–D2).
//!
//! Adds first-class Slate v1 surface forms directly inside `contract-syntax` over the
//! single `grammar_table.rs` vocabulary and shared `contract_syntax::File` AST:
//! - `type Name = { field: Type, ... }` (single-line or multi-line, optional commas/newlines)
//! - `enum Name = Variant | Variant(a: T, ...)` (inline or multi-line `|` arms)
//! - `fn name(...) -> Ret = ...` and `fn name(...) -> Ret:` indented bodies
//! - trailing `:` on indented block headers (`component`, `view`, `routes`, `style`, `source`,
//!   `api`, `action`, `if`, `elif`, `else`, `for`, `empty`, `match`, `provide`, `inject`, `props`,
//!   `chrome`, `fragment`, `task`, `sequence`, `collection`, `test`, `always`/`after`/`never`,
//!   `preview`, `assert`, `theme`, `keyframes`, `font`, `decoration`, `atom`, `params`, `parts`,
//!   `:state`, `::placeholder`, `with style(...)`, `@section`, elements, and component uses)
//! - `elif cond:` branches in views and actions
//! - `Pattern:` arms in indented `match` blocks (`some(x):`, `none:`, `Variant(a):`, `"lit":`, `_:`)
//!   and indented `match expr:` expression blocks (`Pattern: expr`)
//! - `tag#id(...)` shorthand lowering to `id="id"`
//! - `when env.reducedMotion:` inside `style:` blocks

use super::*;

impl Parser<'_> {
    /// Consume an optional Slate trailing `:` that immediately precedes a newline/indent block.
    #[inline]
    pub(super) fn eat_block_colon(&mut self) -> bool {
        if self.at_punct(":") && matches!(self.peek2(), TokenKind::Newline | TokenKind::Eof) {
            self.next();
            true
        } else {
            false
        }
    }

    /// Consume an optional Slate trailing `:` followed by `Newline` (for indented-only blocks).
    #[inline]
    pub(super) fn eat_block_colon_newline(&mut self) -> R<()> {
        self.eat_block_colon();
        self.newline()
    }

    /// Parse Slate `type Name = { field: T [where ...], ... }` into `ShapeDecl` (`LLP 1248` D1).
    pub(super) fn slate_type_decl(&mut self) -> R<ShapeDecl> {
        let span = self.expect_word("type")?;
        let name = self.named_ident(span)?;
        let shape_name = name.clone();
        self.expect_punct("=")?;
        let bm = self.mark();
        self.expect_punct("{")?;
        let mut fields = Vec::new();
        loop {
            while matches!(
                self.peek_kind(),
                TokenKind::Newline | TokenKind::Punct("," | ";")
            ) {
                self.next();
            }
            if self.at_punct("}") || matches!(self.peek_kind(), TokenKind::Eof) {
                break;
            }
            if self.at_slashdash() {
                let sm = self.mark();
                self.next();
                let _ = self.discarding(|p| {
                    let _ = p.field_name()?;
                    p.expect_punct(":")?;
                    let _ = p.type_expr()?;
                    let _ = p.parse_optional_refinement(
                        crate::ast::vnext::RefinementTarget::ShapeField {
                            shape: shape_name.clone(),
                            field: String::new(),
                        },
                    )?;
                    Ok(())
                })?;
                self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
                continue;
            }
            let (fname, fspan) = self.field_name()?;
            self.expect_punct(":")?;
            let ty = self.type_expr()?;
            self.parse_optional_refinement(crate::ast::vnext::RefinementTarget::ShapeField {
                shape: shape_name.clone(),
                field: fname.clone(),
            })?;
            fields.push(Field {
                name: fname,
                ty,
                span: fspan,
            });
            if !self.eat_punct(",")
                && !self.eat_punct(";")
                && !matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Punct("}"))
            {
                return self.err(
                    "syntax-expected",
                    format!(
                        "expected `,`, newline, or `}}` after field in `type {shape_name}`, found {}",
                        describe(self.peek_kind())
                    ),
                );
            }
        }
        self.expect_punct("}")?;
        self.finish(bm, crate::cst::SyntaxKind::BraceBlock);
        self.newline()?;
        for (index, field) in fields.iter().enumerate() {
            if let Some(first) = fields[..index]
                .iter()
                .find(|prior| prior.name == field.name)
            {
                return duplicate("shape field", &field.name, field.span, first.span);
            }
        }
        Ok(ShapeDecl { name, fields, span })
    }

    /// Whether `enum Name = ...` ahead is a Slate payload/unit enum (`Variant | ...`)
    /// rather than a string-vocabulary enum (`enum Sort = *"a" | "b"`).
    pub(super) fn is_slate_enum_eq_ahead(&self) -> bool {
        // `self.pos` is at `enum`; `+1` is name; `+2` is `=`.
        let mut i = self.pos + 3;
        while matches!(
            self.tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Newline | TokenKind::Indent | TokenKind::Punct("|"))
        ) {
            i += 1;
        }
        matches!(
            self.tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Ident(w)) if w.starts_with(|c: char| c.is_ascii_uppercase())
        )
    }

    /// Parse Slate `enum Name = Variant | Variant(field: T, ...)` (inline or indented `|` lines).
    pub(super) fn slate_enum_eq_decl(&mut self) -> R<EnumDecl> {
        let span = self.expect_word("enum")?;
        let name = self.named_ident(span)?;
        self.expect_punct("=")?;
        let mut variants = Vec::new();
        let indented = matches!(self.peek_kind(), TokenKind::Newline)
            && matches!(self.peek2(), TokenKind::Indent);
        if indented {
            self.next();
            self.next();
            while self.block_more() {
                if self.at_slashdash() {
                    let sm = self.mark();
                    self.next();
                    let _ = self.discarding(|p| {
                        p.eat_punct("|");
                        let _ = p.parse_one_enum_variant()?;
                        p.newline()
                    })?;
                    self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
                    continue;
                }
                self.eat_punct("|");
                variants.push(self.parse_one_enum_variant()?);
                self.newline()?;
            }
        } else {
            self.eat_punct("|");
            loop {
                variants.push(self.parse_one_enum_variant()?);
                if !self.eat_punct("|") {
                    break;
                }
            }
            self.newline()?;
        }
        if variants.is_empty() {
            return Err(SyntaxError {
                id: "syntax-enum-empty",
                message: format!("`enum {name}` must declare at least one variant"),
                span,
            });
        }
        for (index, variant) in variants.iter().enumerate() {
            if let Some(first) = variants[..index]
                .iter()
                .find(|prior| prior.name == variant.name)
            {
                return duplicate("enum variant", &variant.name, variant.span, first.span);
            }
        }
        Ok(EnumDecl {
            name,
            variants,
            span,
        })
    }

    fn parse_one_enum_variant(&mut self) -> R<VariantDecl> {
        let (vname, vspan) = self.ident()?;
        if !vname.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(SyntaxError {
                id: "syntax-enum-variant",
                message: format!("enum variant `{vname}` must start with an uppercase letter"),
                span: vspan,
            });
        }
        let mut fields = Vec::new();
        if self.eat_punct("(") {
            while !self.at_punct(")") && !matches!(self.peek_kind(), TokenKind::Eof) {
                let (fname, fspan) = self.field_name()?;
                if let Some(first) = fields.iter().find(|f: &&Field| f.name == fname) {
                    return duplicate("variant field", &fname, fspan, first.span);
                }
                self.expect_punct(":")?;
                let ty = self.type_expr()?;
                fields.push(Field {
                    name: fname,
                    ty,
                    span: fspan,
                });
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")")?;
        }
        Ok(VariantDecl {
            name: vname,
            fields,
            span: vspan,
        })
    }

    /// Parse optional Slate `#id` immediately following a view tag (`button#save(...)`).
    pub(super) fn eat_tag_hash_id(&mut self, tag_span: Span, attrs: &mut Vec<Attr>) -> R<Span> {
        if self.at_punct("#")
            && self.peek().span.line == tag_span.line
            && self.peek().span.col == tag_span.end_col
        {
            let hash_span = self.next().span;
            let (id_name, id_span) = self.ident()?;
            let full_span = Span {
                end_col: id_span.end_col,
                ..hash_span
            };
            attrs.push(Attr {
                name: "id".into(),
                value: Expr::Str(id_name, id_span),
                span: full_span,
                written: true,
            });
            return Ok(full_span);
        }
        Ok(tag_span)
    }

    /// Parse Slate `when env.reducedMotion:` inside a `style:` block (`LLP 1248` D1).
    pub(super) fn parse_slate_style_when(
        &mut self,
        owner: &str,
        allow_expr: bool,
        out: &mut Vec<Attr>,
    ) -> R<()> {
        let mm = self.mark();
        let wspan = self.expect_word("when")?;
        let (root, _) = self.ident()?;
        self.expect_punct(".")?;
        let (field, fspan) = self.ident()?;
        if root != "env" || field != "reducedMotion" {
            return Err(SyntaxError {
                id: "syntax-media-unsupported",
                message: format!(
                    "`when {root}.{field}:` is not admitted in `style`; use `when env.reducedMotion:` (or `light-dark(...)` for color-scheme)"
                ),
                span: fspan,
            });
        }
        let _ = wspan;
        if self.at_punct("{") {
            return self.err(
                "syntax-legacy-brace-block",
                "braced `when env.reducedMotion { ... }` was retired in Contract Slate v1 (LLP 1248): write `when env.reducedMotion:` with indented rows",
            );
        }
        self.eat_block_colon_newline()?;
        let (rows, _) = self.parse_indented_style_rows_pub(&format!("{owner} when"), allow_expr)?;
        self.finish(mm, crate::cst::SyntaxKind::MediaBlock);
        out.extend(rows);
        Ok(())
    }

    /// Parse Slate indented `match expr:` expression block (`Pattern: expr` arms) (`LLP 1248` D1).
    pub(super) fn slate_indented_match_expr(
        &mut self,
        subject: Expr,
        mut below: usize,
        span: Span,
    ) -> R<Expr> {
        self.expect_punct(":")?;
        self.newline()?;
        if !matches!(self.peek_kind(), TokenKind::Indent) {
            return self.err(
                "syntax-empty-block",
                "`match` expression needs an indented block of `Pattern: expr` arms",
            );
        }
        self.next(); // Indent

        let is_option_arm = self.at_ident("some") || self.at_ident("none");
        if is_option_arm {
            let mut some = None;
            let mut none = None;
            while self.block_more() {
                if self.at_ident("some") {
                    let arm_span = self.next().span;
                    self.expect_punct("(")?;
                    let var = self.named_ident(span)?;
                    self.expect_punct(")")?;
                    self.expect_punct(":")?;
                    let body = self.expr()?;
                    below = below.max(self.last);
                    self.newline()?;
                    if some.is_some() {
                        return duplicate("match arm", "some", arm_span, span);
                    }
                    some = Some((var, body));
                } else if self.at_ident("none") {
                    let arm_span = self.next().span;
                    self.next();
                    self.expect_punct(":")?;
                    let body = self.expr()?;
                    below = below.max(self.last);
                    self.newline()?;
                    if none.is_some() {
                        return duplicate("match arm", "none", arm_span, span);
                    }
                    none = Some(body);
                } else {
                    return self.err(
                        "syntax-expected",
                        format!(
                            "expected `some(x):` or `none:` in `match` expression, found {}",
                            describe(self.peek_kind())
                        ),
                    );
                }
            }
            let (var, some_expr) = some.ok_or(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs a `some(x):` arm".into(),
                span,
            })?;
            let none_expr = none.ok_or(SyntaxError {
                id: "contract-match-arms",
                message: "`match` needs a `none:` arm".into(),
                span,
            })?;
            self.built(below, span)?;
            return Ok(Expr::Match {
                subject: Box::new(subject),
                var,
                some: Box::new(some_expr),
                none: Box::new(none_expr),
                span,
            });
        }

        let mut arms = Vec::new();
        while self.block_more() {
            if self.at_slashdash() {
                let sm = self.mark();
                self.next();
                let _ = self.discarding(|p| {
                    let sp = p.peek().span;
                    let _ = p.parse_match_pattern(sp)?;
                    p.expect_punct(":")?;
                    let _ = p.expr()?;
                    p.newline()
                })?;
                self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
                continue;
            }
            let arm_span = self.peek().span;
            if self.at_ident("case") {
                self.next();
            }
            let pattern = self.parse_match_pattern(arm_span)?;
            if !self.eat_punct(":") {
                self.expect_punct("=>")?;
            }
            let body = self.expr()?;
            below = below.max(self.last);
            self.newline()?;
            arms.push(EnumMatchArm {
                pattern,
                body,
                span: arm_span,
            });
        }
        if arms.is_empty() {
            return Err(SyntaxError {
                id: "syntax-enum-match",
                message: "`match` must have at least one arm".into(),
                span,
            });
        }
        self.built(below, span)?;
        Ok(Expr::EnumMatch {
            subject: Box::new(subject),
            outcome: None,
            arms,
            span,
        })
    }
}
