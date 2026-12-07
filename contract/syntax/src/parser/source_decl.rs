//! `source name(param: type, …) as shape T` and its request's lines (LLP
//! 1162.001 D1). The parser reads each line as a key and its words; lowering
//! says what each key means and refuses what it does not admit.

use super::*;

impl Parser<'_> {
    pub(super) fn source_decl(&mut self) -> R<SourceDecl> {
        let span = self.expect_word("source")?;
        let name = self.named_ident(span)?;
        self.expect_punct("(")?;
        let mut params: Vec<Param> = Vec::new();
        while !self.at_punct(")") {
            let (pname, pspan) = self.ident()?;
            if let Some(first) = params.iter().find(|p| p.name == pname) {
                return duplicate("source parameter", &pname, pspan, first.span);
            }
            self.expect_punct(":")?;
            let ty = self.type_expr()?;
            params.push(Param {
                name: pname,
                ty: Some(ty),
                span: pspan,
            });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        let (profile, shape) = if self.eat_punct("->") {
            (SourceProfile::Shape, self.type_expr()?)
        } else {
            self.expect_word("as")?;
            if self.at_ident("remote") {
                self.next();
                let pspan = self.peek().span;
                match self.peek_kind() {
                    TokenKind::Ident(w) if w == "X3RS" => {
                        self.next();
                        (
                            SourceProfile::RemoteX3rs,
                            TypeExpr::Named("string".into(), pspan),
                        )
                    }
                    TokenKind::Ident(w) => {
                        let bad = w.clone();
                        return self.err(
                            "syntax-remote-profile",
                            format!(
                                "`as remote {bad}` is not allowed: a remote source must declare `as remote X3RS` (`X3WD` is sandboxed-only)"
                            ),
                        );
                    }
                    _ => {
                        return self
                            .err("syntax-remote-profile", "expected `X3RS` after `as remote`");
                    }
                }
            } else {
                self.expect_word("shape")?;
                (SourceProfile::Shape, self.type_expr()?)
            }
        };
        let lines = self.required_block_or_brace(span, "source", |p| p.source_line())?;
        Ok(SourceDecl {
            name,
            params,
            profile,
            shape,
            lines,
            span,
        })
    }

    /// One line: a key, then its words, retaining their authored kinds.
    fn source_line(&mut self) -> R<SourceLine> {
        let (key, span) = self.ident()?;
        let mut words = Vec::new();
        loop {
            match self.peek_kind().clone() {
                TokenKind::Str(s) => words.push(SourceWord::Quoted(s)),
                TokenKind::Ident(w) => words.push(SourceWord::Bare(w)),
                TokenKind::Number(_) => {
                    let spelling = self.number_spelling(self.peek().span).to_owned();
                    words.push(SourceWord::Number(spelling));
                }
                TokenKind::Punct("-") if key == "max-pages" => {
                    words.push(SourceWord::Bare("-".into()));
                }
                TokenKind::Newline
                | TokenKind::Eof
                | TokenKind::Dedent
                | TokenKind::Punct("}" | ";") => break,
                other => {
                    return self.err(
                        "syntax-source-line",
                        format!(
                            "a `source`'s line is a key and its words in quotes (`url \"https://…\"`, `header \"Accept\" \"text/csv\"`), found {}",
                            describe(&other)
                        ),
                    )
                }
            }
            self.next();
        }
        if !matches!(self.peek_kind(), TokenKind::Dedent) {
            self.item_end()?;
        }
        Ok(SourceLine { key, words, span })
    }
}
