//! `source name(param: type, …) as shape T` and its request's lines (LLP
//! 1162.001 D1). The parser reads each line as a key and its words; lowering
//! says what each key means and refuses what it does not admit.

use super::*;

impl Parser<'_> {
    /// Parse a shared transport `api Name` group (`LLP 1217.000` D4): shared `url`, `header`,
    /// `body`, `auth`, etc. lines inherited by every nested `source` declaration in the block.
    pub(super) fn api_decl(&mut self) -> R<Vec<SourceDecl>> {
        let span = self.expect_word("api")?;
        let _group = self.named_ident(span)?;
        self.newline()?;
        let mut shared: Vec<SourceLine> = Vec::new();
        let mut sources: Vec<SourceDecl> = Vec::new();
        self.block(|p| {
            if p.at_ident("source") {
                sources.push(p.source_decl()?);
            } else {
                shared.push(p.source_line()?);
            }
            Ok(())
        })?;
        if sources.is_empty() {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: "`api` group needs at least one `source` declaration".into(),
                span,
            });
        }
        let base_url = shared.iter().find_map(|l| {
            if l.key == "url" {
                l.words.first().map(|w| w.as_str().to_string())
            } else {
                None
            }
        });
        for src in &mut sources {
            expand_verb_lines(&mut src.lines, base_url.as_deref());
            // Inherit shared non-url lines not overridden by the source.
            let mut inherited = Vec::new();
            for line in &shared {
                if line.key == "url" {
                    continue;
                }
                let overridden = if line.key == "header" {
                    src.lines.iter().any(|l| {
                        l.key == "header"
                            && l.words.first().map(SourceWord::as_str)
                                == line.words.first().map(SourceWord::as_str)
                    })
                } else {
                    src.lines.iter().any(|l| l.key == line.key)
                };
                if !overridden {
                    inherited.push(line.clone());
                }
            }
            if !src.lines.iter().any(|l| l.key == "url") {
                if let Some(base) = shared.iter().find(|l| l.key == "url") {
                    inherited.insert(0, base.clone());
                }
            }
            inherited.append(&mut src.lines);
            src.lines = inherited;
        }
        Ok(sources)
    }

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
                default: None,
                span: pspan,
            });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        self.expect_word("as")?;
        self.expect_word("shape")?;
        let shape = self.type_expr()?;
        self.newline()?;
        let mut lines = self.required_block(span, "source", |p| p.source_line())?;
        expand_verb_lines(&mut lines, None);
        Ok(SourceDecl {
            name,
            params,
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
                TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent => break,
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
            self.newline()?;
        }
        Ok(SourceLine { key, words, span })
    }
}

/// Expand HTTP verb shorthands (`get "/notes"`, `post "/notes"`, `put`, `patch`, `delete`)
/// and join relative paths onto an enclosing `api` group's base `url`.
fn expand_verb_lines(lines: &mut Vec<SourceLine>, base_url: Option<&str>) {
    let mut expanded = Vec::with_capacity(lines.len() + 1);
    for mut line in lines.drain(..) {
        let verb = match line.key.as_str() {
            "get" => Some("GET"),
            "post" => Some("POST"),
            "put" => Some("PUT"),
            "patch" => Some("PATCH"),
            "delete" => Some("DELETE"),
            _ => None,
        };
        if let Some(method) = verb {
            let path = line
                .words
                .first()
                .map(|w| w.as_str().to_string())
                .unwrap_or_default();
            let full = join_url(base_url, &path);
            if method != "GET" {
                expanded.push(SourceLine {
                    key: "method".into(),
                    words: vec![SourceWord::Quoted(method.into())],
                    span: line.span,
                });
            }
            expanded.push(SourceLine {
                key: "url".into(),
                words: vec![SourceWord::Quoted(full)],
                span: line.span,
            });
        } else {
            if line.key == "url" {
                if let Some(first) = line.words.first_mut() {
                    let joined = join_url(base_url, first.as_str());
                    *first = SourceWord::Quoted(joined);
                }
            }
            expanded.push(line);
        }
    }
    *lines = expanded;
}

fn join_url(base: Option<&str>, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_string();
    }
    match base {
        Some(b) => format!(
            "{}/{}",
            b.trim_end_matches('/'),
            path.trim_start_matches('/')
        ),
        None => path.to_string(),
    }
}
