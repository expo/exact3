//! Payload-bearing `enum` declarations, opaque `Id<T[, carrier]>` types,
//! `parseId<T[, carrier]>(v)` ingress expressions, and exhaustive enum `match`
//! expressions (LLP 1196 D2).

use super::*;

impl Parser<'_> {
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
                _ => {
                    return Err(SyntaxError {
                        id: "syntax-id-carrier",
                        message: format!(
                            "`Id` carrier must be `string` or `number`, found `{word}`"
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
    /// (`[case] Uppercase…`, `[case] "lit"`, or `[case] _`) rather than Option `some`/`none`.
    pub(super) fn is_enum_match_ahead(&self) -> bool {
        let mut i = self.pos;
        loop {
            while matches!(
                self.tokens.get(i).map(|t| &t.kind),
                Some(
                    TokenKind::Newline
                        | TokenKind::Indent
                        | TokenKind::Dedent
                        | TokenKind::Punct("{" | ";" | ":")
                )
            ) {
                i += 1;
            }
            if matches!(
                self.tokens.get(i).map(|t| &t.kind),
                Some(TokenKind::Punct("/-"))
            ) {
                i += 1;
                continue;
            }
            break;
        }
        if matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Ident(w)) if w == "case") {
            i += 1;
        }
        matches!(
            self.tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Ident(w)) if w == "_" || w.starts_with(|c: char| c.is_ascii_uppercase())
        ) || matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Str(_)))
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

    fn braced_match_pattern(&mut self) -> R<(Span, MatchPattern)> {
        if self.at_ident("else") {
            let span = self.next().span;
            self.retired.push(SyntaxError {
                id: "syntax-match-default",
                message: "write `case _ =>` for the default match arm".into(),
                span,
            });
            self.edits
                .push(crate::migrate::Edit::new(span, span, "case _"));
            return Ok((span, MatchPattern::Wildcard));
        }
        let span = self.expect_word("case")?;
        Ok((span, self.parse_match_pattern(span)?))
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
                    p.braced_match_pattern()?;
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
            let (arm_span, pattern) = self.braced_match_pattern()?;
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
            if !comma && !self.at_punct("}") && !self.at_ident("case") && !self.at_ident("else") {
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
