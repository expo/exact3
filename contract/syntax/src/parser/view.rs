//! The view arms live in separate frames from the recursive dispatcher.

use super::*;

impl Parser<'_> {
    #[inline(never)]
    pub(super) fn record_extent(&mut self, span: Span) {
        let end = self.tokens[..self.pos].iter().rev().find(|t| {
            !matches!(
                t.kind,
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
            )
        });
        self.names
            .extents
            .insert(span, end.map_or(span, |t| t.span));
    }

    pub(super) fn view_block(&mut self) -> R<Vec<Node>> {
        if matches!(self.peek_kind(), TokenKind::Indent) {
            self.next();
            self.view_rest()
        } else {
            Ok(Vec::new())
        }
    }

    pub(super) fn view_rest(&mut self) -> R<Vec<Node>> {
        let mut out = Vec::new();
        // Push into the destination directly to keep a large Node result off
        // each recursive frame.
        while self.block_more() {
            if self.at_ident("let")
                && matches!(self.peek2(), TokenKind::Ident(_) | TokenKind::Punct("{"))
            {
                self.view_let_binding(&mut out, false)?;
                break;
            }
            self.node(&mut out)?;
        }
        Ok(out)
    }

    /// `if cond`, with `else if` and `else` as an action's (@ref LLP 1116.015 D1).
    #[inline(never)]
    pub(super) fn node_if(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.next();
        if self.at_ident("let") {
            return self.node_if_let(span, out);
        }
        let cond = self.expr()?;
        self.newline()?;
        let then = self.view_block_allow_empty(span, "if")?;
        let mut otherwise = Vec::new();
        if self.at_ident("else") {
            self.next();
            // `else if` is an `else` whose one node is the next `if`.
            if self.at_ident("if") || self.at_ident("when") {
                let retired = self.at_ident("when");
                let first = self.retired.len();
                self.node(&mut otherwise)?;
                if retired {
                    self.retired[first].id = "syntax-else-keyword";
                }
            } else {
                self.after_else("if")?;
                otherwise = self.view_block_allow_empty(span, "else")?;
            }
        }
        self.record_extent(span);
        out.push(Node::When {
            tag: 0,
            cond,
            then,
            otherwise,
            span,
        });
        Ok(())
    }
    /// `for x in xs key=…`, `for x, i in xs key=…`, or `for { a, b }[, i] in xs key=a`
    /// (@ref LLP 1116.015 D1, LLP 1217.004 R2/R3).
    #[inline(never)]
    pub(super) fn node_for(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.next();
        let mut seen_locals: Vec<(String, Span)> = Vec::new();
        let (var, pat) = if self.at_punct("{") {
            let pat = self.parse_record_pat(0, &mut seen_locals)?;
            let synth = self.fresh_hygienic("item");
            (synth, Some(Box::new(pat)))
        } else {
            let var = self.named_ident(span)?;
            seen_locals.push((var.clone(), self.names.name(span)));
            (var, None)
        };
        let index = if self.at_punct(",") {
            self.next();
            let var_span = self.names.name(span);
            let idx_span = self.peek().span;
            let index = self.named_ident(span)?;
            if let Some((_, first)) = seen_locals.iter().find(|(n, _)| n == &index) {
                return Err(SyntaxError {
                    id: "syntax-duplicate-declaration",
                    message: format!(
                        "`{index}` is bound twice in `for` (first at line {})",
                        first.line
                    ),
                    span: idx_span,
                });
            }
            self.names.names.insert(self.names.name(span), var_span);
            Some(index)
        } else {
            None
        };
        self.expect_word("in")?;
        let list = self.expr()?;
        let mut key = if self.at_ident("key") {
            self.expect_word("key")?;
            self.expect_punct("=")?;
            self.expr()?
        } else if pat.is_none() {
            if let Some(key) = self.implicit_collection_key(&list, &var, span) {
                key
            } else {
                return self.err(
                    "syntax-expected",
                    format!(
                        "add `key={var}.<its id field>`, a field no two items share: a `for` keeps \
                         each row's state by its key"
                    ),
                );
            }
        } else {
            return self.err(
                "syntax-expected",
                "add `key=<its id field>`, a field no two items share: a `for` keeps \
                 each row's state by its key",
            );
        };
        self.newline()?;
        let mut body = self.view_block()?;
        if let Some(pat_ref) = pat.as_deref() {
            super::pat::rewrite_expr_pat(&mut key, &var, pat_ref, index.as_deref());
            super::pat::rewrite_nodes_pat(&mut body, &var, pat_ref, index.as_deref());
        }
        self.record_extent(span);
        out.push(Node::Each {
            tag: 0,
            var,
            index,
            list,
            key,
            body,
            pat,
            span,
        });
        Ok(())
    }
    #[inline(never)]
    pub(super) fn node_match(&mut self, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.next();
        let subject = self.expr()?;
        self.newline()?;
        let legacy = matches!(self.peek_kind(), TokenKind::Indent)
            && matches!(self.peek2(), TokenKind::Ident(w) if w == "case");
        if legacy && self.strict_vnext {
            return self.err(
                "syntax-legacy-match",
                "legacy `case` arms in `match` are removed in Exact 3 (`P17`): write `Pattern => ...` without `case`",
            );
        }
        if !legacy && matches!(self.peek_kind(), TokenKind::Indent) {
            return self.match_view_indented(subject, span, out);
        }
        let mut some = None;
        let mut none = None;
        if matches!(self.peek_kind(), TokenKind::Indent) {
            self.next();
            loop {
                match self.peek_kind() {
                    TokenKind::Dedent => {
                        self.next();
                        break;
                    }
                    TokenKind::Eof => break,
                    TokenKind::Newline => {
                        self.next();
                    }
                    _ => {
                        let (var, case_span) = self.match_case_header(span)?;
                        if let Some(var) = var {
                            if some.is_some() {
                                return duplicate("match arm", "some", case_span, span);
                            }
                            some = Some((var, self.view_block()?));
                        } else {
                            if none.is_some() {
                                return duplicate("match arm", "none", case_span, span);
                            }
                            none = Some(self.view_block()?);
                        }
                    }
                }
            }
        }
        let some = some.ok_or(SyntaxError {
            id: "contract-match-arms",
            message: "`match` needs `case some(x)`".into(),
            span,
        })?;
        let none = none.ok_or(SyntaxError {
            id: "contract-match-arms",
            message: "`match` needs `case none`".into(),
            span,
        })?;
        self.record_extent(span);
        out.push(Node::Match {
            tag: 0,
            subject,
            some,
            none,
            pat: None,
            span,
        });
        Ok(())
    }

    #[inline(never)]
    fn match_case_header(&mut self, span: Span) -> R<(Option<String>, Span)> {
        let case_span = self.expect_word("case")?;
        if self.at_ident("some") {
            self.next();
            self.expect_punct("(")?;
            let var = self.named_ident(span)?;
            self.expect_punct(")")?;
            self.case_end(Some(&var), "elements")?;
            Ok((Some(var), case_span))
        } else {
            self.case_word("none")?;
            self.case_end(None, "elements")?;
            Ok((None, case_span))
        }
    }

    /// The end of a block `match`'s `case some(var)` or `case none` line,
    /// whose arm (`what` it holds) is the indented lines under it. `=>` is
    /// the inline `match`'s, so it is named with the form to write.
    pub(super) fn case_end(&mut self, var: Option<&str>, what: &str) -> R<()> {
        if !self.at_punct("=>") {
            return self.newline();
        }
        let case = var.map_or("case none".to_string(), |v| format!("case some({v})"));
        let inline = if what == "statements" {
            "`x = match subject { case some(v) => v, case none => 0 }`"
        } else {
            "`text (match subject { case some(v) => v, case none => \"\" })`"
        };
        self.err(
            "syntax-case-arrow",
            format!(
                "a block `match` takes no `=>`: end the line at `{case}` and write its {what} on \
                 the indented lines under it; `=>` is the inline `match`'s, which is a value: {inline}"
            ),
        )
    }
    #[inline(never)]
    pub(super) fn node_use(
        &mut self,
        mut word: String,
        mut span: Span,
        out: &mut Vec<Node>,
    ) -> R<()> {
        self.next();
        if self.eat_punct(".") {
            let (member, mspan) = self.ident()?;
            word = format!("{word}.{member}");
            if mspan.line == span.line {
                span.end_col = mspan.end_col;
            }
        }
        self.expect_punct("(")?;
        let args = self.named_args()?;
        self.newline()?;
        let children = self.view_block()?;
        self.record_extent(span);
        out.push(Node::Use {
            name: word,
            args,
            children,
            span,
        });
        Ok(())
    }
    #[inline(never)]
    pub(super) fn node_element(&mut self, word: String, span: Span, out: &mut Vec<Node>) -> R<()> {
        self.next();
        let mut positional = Vec::new();
        let mut attrs = Vec::new();
        let paren_call = self.at_paren_element_call(span);
        if paren_call {
            self.parse_paren_element_args(&word, span, &mut positional, &mut attrs)?;
        } else {
            if self.strict_vnext
                && !matches!(
                    self.peek_kind(),
                    TokenKind::Newline | TokenKind::Eof | TokenKind::Indent | TokenKind::Dedent
                )
            {
                return self.err_legacy_attrs(&word, false);
            }
            self.attr_line(&mut positional, &mut attrs, false, Some((&word, span)))?;
        }
        self.newline()?;
        let mut children = Vec::new();
        if matches!(self.peek_kind(), TokenKind::Indent) {
            self.next();
            while (!paren_call && self.at_continuation()) || self.at_part() || self.at_state() {
                if self.at_part() {
                    self.parse_element_part(&word, false, &mut attrs)?;
                    continue;
                }
                if self.at_state() {
                    self.parse_element_state(&word, false, &mut attrs)?;
                    continue;
                }
                if self.strict_vnext {
                    return self.err_legacy_attrs(&word, true);
                }
                self.attr_line(&mut positional, &mut attrs, true, Some((&word, span)))?;
                self.newline()?;
            }
            children = self.view_rest()?;
        }
        // LLP 1017.001 / LLP 1217.000 D1: primary `button` and `link` positional
        // argument is its visible text child, not a prop on the pressable itself.
        if matches!(word.as_str(), "button" | "link") && positional.len() == 1 {
            self.wrap_pressable_text(&mut positional, &mut children, span)?;
        }
        let tag = heading(word, span, &mut attrs)?;
        self.record_extent(span);
        out.push(Node::Element {
            tag,
            positional,
            attrs,
            children,
            span,
            instance: 0,
        });
        Ok(())
    }

    #[inline(never)]
    fn err_legacy_attrs(&self, word: &str, continuation: bool) -> R<()> {
        let message = if continuation {
            format!(
                "indented attribute continuations on `{word}` are removed in Exact 3 (`P17`): put attributes inside `{word}(...)`"
            )
        } else {
            format!(
                "bare space-separated attributes on `{word}` are removed in Exact 3 (`P17`): write `{word}(...)` instead"
            )
        };
        self.err("syntax-legacy-attrs", message)
    }

    #[inline(never)]
    fn parse_element_part(&mut self, word: &str, in_style: bool, attrs: &mut Vec<Attr>) -> R<()> {
        self.part(&format!("`{word}`"), in_style, attrs)
    }

    #[inline(never)]
    fn parse_element_state(&mut self, word: &str, in_style: bool, attrs: &mut Vec<Attr>) -> R<()> {
        self.state_part(&format!("`{word}`"), in_style, attrs)
    }

    #[inline(never)]
    fn wrap_pressable_text(
        &self,
        positional: &mut Vec<Expr>,
        children: &mut Vec<Node>,
        span: Span,
    ) -> R<()> {
        if self.view_depth >= 256 {
            return self.err("syntax-view-depth", "views nest more than 256 sites deep");
        }
        children.insert(
            0,
            Node::Element {
                tag: "text".into(),
                positional: vec![positional.remove(0)],
                attrs: Vec::new(),
                children: Vec::new(),
                span,
                instance: 0,
            },
        );
        Ok(())
    }
}

/// LLP 1116.017 D1: HTML's heading elements are headings, the level in the
/// name; every host then sees the one form, `text role="heading"`. Apart from
/// `node_element`, whose frame every nested view node costs.
#[inline(never)]
fn heading(word: String, span: Span, attrs: &mut Vec<Attr>) -> R<String> {
    let level = match word.as_str() {
        "h1" => 1.0,
        "h2" => 2.0,
        "h3" => 3.0,
        "h4" => 4.0,
        "h5" => 5.0,
        "h6" => 6.0,
        _ => return Ok(word),
    };
    if let Some(a) = attrs
        .iter()
        .find(|a| matches!(a.name.as_str(), "role" | "aria-level"))
    {
        return Err(SyntaxError {
            id: "syntax-heading-level",
            message: format!(
                "an `{word}` is a heading of level {level}: drop its `{}`, or write `text … role=\"heading\" aria-level=…` for a level the app computes",
                a.name
            ),
            span: a.span,
        });
    }
    for (name, value) in [
        ("role", Expr::Str("heading".into(), span)),
        ("aria-level", Expr::Number(level, span)),
    ] {
        attrs.push(Attr {
            name: name.into(),
            value,
            span,
            written: true,
        });
    }
    Ok("text".into())
}
