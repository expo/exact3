//! Payload-bearing `enum` declarations, opaque `Id<T[, carrier]>` types,
//! `parseId<T[, carrier]>(v)` ingress expressions, and exhaustive enum `match`
//! expressions (LLP 1196 D2).

use super::*;

impl Parser<'_> {
    /// `enum Name` followed by an indented block of `Variant` or
    /// `Variant(field: type, …)` declarations.
    pub(super) fn enum_decl(&mut self) -> R<EnumDecl> {
        let span = self.expect_word("enum")?;
        let name = self.named_ident(span)?;
        let variants = self.block_or_brace(|p| {
            let (vname, vspan) = p.ident()?;
            if !vname.starts_with(|c: char| c.is_ascii_uppercase()) {
                return Err(SyntaxError {
                    id: "syntax-enum-variant",
                    message: format!("enum variant `{vname}` must start with an uppercase letter"),
                    span: vspan,
                });
            }
            let mut fields = Vec::new();
            if p.eat_punct("(") {
                while !p.at_punct(")") {
                    let (fname, fspan) = p.field_name()?;
                    if let Some(first) = fields.iter().find(|f: &&Field| f.name == fname) {
                        return duplicate("variant field", &fname, fspan, first.span);
                    }
                    p.expect_punct(":")?;
                    let ty = p.type_expr()?;
                    fields.push(Field {
                        name: fname,
                        ty,
                        span: fspan,
                    });
                    if !p.eat_punct(",") {
                        break;
                    }
                }
                p.expect_punct(")")?;
            }
            p.item_end()?;
            Ok(VariantDecl {
                name: vname,
                fields,
                span: vspan,
            })
        })?;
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

    /// `Id<Entity>`, `Id<Entity, string>`, or `Id<Entity, number>`.
    pub(super) fn id_type(&mut self, span: Span) -> R<TypeExpr> {
        let (entity, carrier) = self.id_type_args()?;
        Ok(TypeExpr::Id(entity, carrier, span))
    }

    /// `parseId<Entity[, string|number]>(expr)`.
    pub(super) fn parse_id_expr(&mut self, span: Span) -> R<Expr> {
        let (entity, carrier) = self.id_type_args()?;
        self.expect_punct("(")?;
        let expr = self.expr()?;
        let below = self.last;
        self.expect_punct(")")?;
        self.built(below, span)?;
        Ok(Expr::ParseId {
            entity,
            carrier,
            expr: Box::new(expr),
            span,
        })
    }

    /// `<Entity>` or `<Entity, string|number>`.
    fn id_type_args(&mut self) -> R<(String, IdCarrier)> {
        self.expect_punct("<")?;
        let (entity, _) = self.ident()?;
        let carrier = if self.eat_punct(",") {
            let (word, at) = self.ident()?;
            match word.as_str() {
                "string" => IdCarrier::String,
                "number" => IdCarrier::Number,
                "int" => IdCarrier::Int,
                _ => {
                    return Err(SyntaxError {
                        id: "syntax-id-carrier",
                        message: format!(
                            "`Id` carrier must be `string`, `int`, or `number`, found `{word}`"
                        ),
                        span: at,
                    });
                }
            }
        } else {
            IdCarrier::String
        };
        self.expect_punct(">")?;
        Ok((entity, carrier))
    }

    /// Whether the `match` block ahead starts with a multi-arm pattern
    /// (`case Uppercase…`, `case "lit"`, or `case _`) rather than Option `case some`/`none`.
    pub(super) fn is_enum_match_ahead(&self) -> bool {
        let mut i = self.pos;
        loop {
            while matches!(
                self.tokens.get(i).map(|t| &t.kind),
                Some(
                    TokenKind::Newline
                        | TokenKind::Indent
                        | TokenKind::Dedent
                        | TokenKind::Punct("{" | ";")
                )
            ) {
                i += 1;
            }
            if matches!(
                self.tokens.get(i).map(|t| &t.kind),
                Some(TokenKind::Punct("/-"))
            ) {
                // Skip past the slashdashed arm's `case` token to peek at it? Even simpler:
                // check the token right after `/-` if it's `case` — no, inspect next non-comment arm;
                // conservatively inspect the token after `/- case` if no better arm exists.
                i += 1;
                continue;
            }
            break;
        }
        if !matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Ident(w)) if w == "case")
        {
            return false;
        }
        matches!(
            self.tokens.get(i + 1).map(|t| &t.kind),
            Some(TokenKind::Ident(w)) if w == "_" || w.starts_with(|c: char| c.is_ascii_uppercase())
        ) || matches!(
            self.tokens.get(i + 1).map(|t| &t.kind),
            Some(TokenKind::Str(_))
        )
    }

    /// Parse a single multi-arm match pattern after `case` has been consumed:
    /// `_`, `"a" | "b"`, or `[Enum.]Variant[(a, b)]`.
    pub(super) fn parse_match_pattern(&mut self, arm_span: Span) -> R<MatchPattern> {
        if self.at_ident("_") {
            self.next();
            return Ok(MatchPattern::Wildcard);
        }
        if matches!(self.peek_kind(), TokenKind::Str(_)) {
            let mut lits = Vec::new();
            loop {
                let tok = self.next();
                let TokenKind::Str(s) = tok.kind else {
                    return self.err(
                        "syntax-enum-match",
                        format!(
                            "expected a string literal pattern, found {}",
                            describe(&tok.kind)
                        ),
                    );
                };
                if lits.contains(&s) {
                    return duplicate("match pattern", &s, tok.span, arm_span);
                }
                lits.push(s);
                if !self.eat_punct("|") {
                    break;
                }
            }
            return Ok(MatchPattern::StrLits(lits));
        }
        let (first, first_span) = self.ident()?;
        let (qualifier, variant) = if self.eat_punct(".") {
            let (v, _) = self.ident()?;
            (Some(first), v)
        } else {
            (None, first)
        };
        if !variant.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(SyntaxError {
                id: "syntax-enum-match",
                message: format!(
                    "expected an enum/outcome variant name, string literal, or `_`, found `{variant}`"
                ),
                span: first_span,
            });
        }
        let mut bindings = Vec::new();
        if self.eat_punct("(") {
            while !self.at_punct(")") {
                let (bname, bspan) = self.ident()?;
                if bname != "_" && bindings.iter().any(|existing: &String| existing == &bname) {
                    return duplicate("match binding", &bname, bspan, arm_span);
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

    /// Parse `{ case <pattern> => expr, … }` after `{` has been consumed.
    pub(super) fn enum_match_expr(
        &mut self,
        subject: Expr,
        mut below: usize,
        span: Span,
    ) -> R<Expr> {
        let mut arms = Vec::new();
        loop {
            while matches!(
                self.peek_kind(),
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
            ) {
                self.next();
            }
            if self.eat_punct("}") {
                break;
            }
            if self.at_slashdash() {
                let sm = self.mark();
                self.next();
                let _ = self.discarding(|p| {
                    let sp = p.expect_word("case")?;
                    let _ = p.parse_match_pattern(sp)?;
                    p.expect_punct("=>")?;
                    p.skip_newlines();
                    let _ = p.expr()?;
                    p.skip_newlines();
                    p.eat_punct(",");
                    Ok(())
                })?;
                self.finish(sm, crate::cst::SyntaxKind::SlashdashItem);
                continue;
            }
            let arm_span = self.expect_word("case")?;
            let pattern = self.parse_match_pattern(arm_span)?;
            self.expect_punct("=>")?;
            self.skip_newlines();
            let body = self.expr()?;
            below = below.max(self.last);
            arms.push(EnumMatchArm {
                pattern,
                body,
                span: arm_span,
            });
            self.skip_newlines();
            let comma = self.eat_punct(",");
            while matches!(
                self.peek_kind(),
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
            ) {
                self.next();
            }
            if !comma && !self.at_punct("}") && !self.at_ident("case") {
                return self.err(
                    "syntax-expected",
                    format!(
                        "expected `,` or `}}` after enum match arm, found {}",
                        describe(self.peek_kind())
                    ),
                );
            }
        }
        if arms.is_empty() {
            return Err(SyntaxError {
                id: "syntax-enum-match",
                message: "`match` must have at least one `case` arm".into(),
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
