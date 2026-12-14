//! Shared Option A′/B block combinators, side-table-isolated slashdash discarding,
//! and zero-cost parser CST event recording (`LLP 1223.000` D2–D4).

use super::*;
use crate::cst::SyntaxKind;

/// Copyable start marker for a completed-interval CST node (`LLP 1223.000` D4).
///
/// Marks abandoned on `Err` drop with zero stack imbalance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CstMark(pub(crate) u32);

/// One completed grammar interval referencing [`crate::lex_raw::RawToken`] indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CstEvent {
    /// Inclusive raw token index.
    pub(crate) start_raw: u32,
    /// Exclusive raw token index.
    pub(crate) end_raw: u32,
    /// Grammar-aware node kind.
    pub(crate) kind: SyntaxKind,
    /// Monotonic emission order (breaks ties for identical spans).
    pub(crate) seq: u32,
}

/// Optional parser-attached CST event sink (`None` during normal compile → 0 overhead).
#[derive(Debug, Default)]
pub(crate) struct CstSink {
    pub(crate) events: Vec<CstEvent>,
    seq: u32,
}

impl CstSink {
    pub(crate) fn record(&mut self, start_raw: u32, end_raw: u32, kind: SyntaxKind) {
        if end_raw <= start_raw {
            return;
        }
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        self.events.push(CstEvent {
            start_raw,
            end_raw,
            kind,
            seq,
        });
    }
}

impl Parser<'_> {
    /// Open a CST marker at the next non-synthetic raw token index.
    #[inline]
    pub(crate) fn mark(&self) -> Option<CstMark> {
        self.cst.as_ref()?;
        for t in &self.tokens[self.pos..] {
            if let Some(raw) = t.raw_idx {
                return Some(CstMark(raw));
            }
        }
        None
    }

    /// Close a CST marker at the end of the most recently consumed raw token.
    #[inline]
    pub(crate) fn finish(&mut self, mark: Option<CstMark>, kind: SyntaxKind) {
        let (Some(CstMark(start)), Some(sink)) = (mark, self.cst.as_mut()) else {
            return;
        };
        let end = self.tokens[..self.pos]
            .iter()
            .rev()
            .find_map(|t| t.raw_idx.map(|r| r + 1))
            .unwrap_or(start);
        sink.record(start, end, kind);
    }

    /// Deterministic sequential binder for `??` / `?.` (`__opt_0`, `__opt_1`, ...),
    /// invariant to line/column shifts during formatting (`LLP 1223.000` D1/D5).
    pub(super) fn fresh_opt_var(&mut self) -> String {
        let id = self.opt_seq;
        self.opt_seq += 1;
        format!("__opt_{id}")
    }

    /// Consume zero or more physical `Newline` tokens.
    #[inline]
    pub(super) fn skip_newlines(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline) {
            self.next();
        }
    }

    /// Look past `Newline` tokens to test whether `word` immediately follows.
    pub(super) fn peek_past_newlines_is(&self, word: &str) -> bool {
        let mut i = self.pos;
        while i < self.tokens.len() && matches!(self.tokens[i].kind, TokenKind::Newline) {
            i += 1;
        }
        matches!(self.tokens.get(i).map(|t| &t.kind), Some(TokenKind::Ident(w)) if w == word)
    }

    /// Look past `Newline` tokens to test whether `/-` followed by `word` immediately follows.
    pub(super) fn peek_past_newlines_slashdash_word(&self, word: &str) -> bool {
        let mut i = self.pos;
        while i < self.tokens.len() && matches!(self.tokens[i].kind, TokenKind::Newline) {
            i += 1;
        }
        matches!(
            self.tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Punct("/-"))
        ) && matches!(self.tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Ident(w)) if w == word)
    }

    /// Execute `f` while isolating every AST side-table mutation (`names`, `holes`,
    /// `expression_ranges`, `free`, `retired`, `edits`, `methods`, `recovered`, `hidden`,
    /// `opt_seq`), keeping `self.cst` active so disabled slashdash items format losslessly
    /// (`LLP 1223.000` D3).
    pub(super) fn discarding<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved_names = std::mem::take(&mut self.names);
        let saved_expr_ranges = std::mem::take(&mut self.expression_ranges);
        let saved_free = std::mem::take(&mut self.free);
        let saved_retired = std::mem::take(&mut self.retired);
        let saved_edits = std::mem::take(&mut self.edits);
        let saved_options = self.canonical_option_edits.take();
        let saved_methods = std::mem::take(&mut self.methods);
        let saved_recovered = std::mem::take(&mut self.recovered);
        let saved_hidden = std::mem::take(&mut self.hidden);
        let saved_opt_seq = self.opt_seq;

        let res = f(self);

        self.names = saved_names;
        self.expression_ranges = saved_expr_ranges;
        self.free = saved_free;
        self.retired = saved_retired;
        self.edits = saved_edits;
        self.canonical_option_edits = saved_options;
        self.methods = saved_methods;
        self.recovered = saved_recovered;
        self.hidden = saved_hidden;
        self.opt_seq = saved_opt_seq;
        res
    }

    /// Parse an indented Slate block (`:` followed by newline + indented items),
    /// refusing retired Option B `{ ... }` block delimiters (`LLP 1248` D1, `P17`, `W5`).
    pub(super) fn block_or_brace<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> R<T>,
    ) -> R<Vec<T>> {
        if self.at_punct("{") {
            return self.err(
                "syntax-legacy-brace-block",
                "braced `{ ... }` blocks were retired in Contract Slate v1 (LLP 1248): use a trailing `:` and an indented block",
            );
        }
        self.eat_block_colon();
        self.newline()?;
        let m = self.mark();
        let mut items = Vec::new();
        self.block(|p| {
            if p.at_slashdash() {
                let sm = p.mark();
                p.next(); // `/-`
                p.discarding(&mut item)?;
                p.finish(sm, SyntaxKind::SlashdashItem);
                return Ok(());
            }
            items.push(item(p)?);
            Ok(())
        })?;
        self.finish(m, SyntaxKind::IndentBlock);
        Ok(items)
    }

    /// Like [`Self::block_or_brace`], requiring at least one non-slashdashed item.
    pub(super) fn required_block_or_brace<T>(
        &mut self,
        span: Span,
        construct: &str,
        item: impl FnMut(&mut Self) -> R<T>,
    ) -> R<Vec<T>> {
        let items = self.block_or_brace(item)?;
        if items.is_empty() {
            return Err(SyntaxError {
                id: "syntax-empty-block",
                message: format!("`{construct}` needs a non-empty body"),
                span,
            });
        }
        Ok(items)
    }

    /// Consume an optional line terminator: inside `{ ... }` blocks, `Newline`, `;`, or
    /// upcoming `}` all terminate an item cleanly; in indent mode, requires `Newline`.
    pub(super) fn item_end(&mut self) -> R<()> {
        if self.at_punct("}") || matches!(self.peek_kind(), TokenKind::Eof) {
            return Ok(());
        }
        if self.eat_punct(";") {
            return Ok(());
        }
        self.newline()
    }

    /// Parse action `if` / `else if` / `else` supporting both Option A′ indent and Option B `{ ... }`.
    pub(super) fn stmt_if(&mut self, action: Span) -> R<Stmt> {
        let span = self.expect_word("if")?;
        let cond = self.expr()?;
        let then = self.required_block_or_brace(span, "if", |p| p.stmt(action))?;
        let mut otherwise = Vec::new();
        if self.peek_past_newlines_slashdash_word("else") {
            self.skip_newlines();
            let sm = self.mark();
            self.next();
            let _ = self.discarding(|p| {
                p.next();
                if p.at_ident("if") {
                    let _ = p.stmt(action)?;
                } else {
                    let _ = p.required_block_or_brace(span, "else", |q| q.stmt(action))?;
                }
                Ok(())
            })?;
            self.finish(sm, SyntaxKind::SlashdashItem);
        } else if self.peek_past_newlines_is("elif") {
            self.skip_newlines();
            otherwise = vec![self.stmt_if_kw(action, "elif")?];
        } else if self.peek_past_newlines_is("else") {
            self.skip_newlines();
            self.next();
            if self.at_ident("if") {
                return self.err(
                    "syntax-legacy-else-if",
                    "`else if` was retired in Contract Slate v1 (LLP 1248): write `elif <cond>:`",
                );
            } else if self.at_ident("when") {
                return self.err("syntax-else-keyword", "write `elif`");
            } else if self.at_punct("{") {
                return self.err(
                    "syntax-legacy-brace-block",
                    "braced `{ ... }` blocks were retired in Contract Slate v1 (LLP 1248): write `else:` with an indented block",
                );
            } else {
                self.eat_block_colon();
                self.after_else("if")?;
                otherwise = self.required_block(span, "else", |p| p.stmt(action))?;
            }
        }
        Ok(Stmt::If {
            cond,
            then,
            otherwise,
            span,
        })
    }

    pub(super) fn stmt_if_kw(&mut self, action: Span, kw: &'static str) -> R<Stmt> {
        const MAX_STMT_DEPTH: usize = 64;
        if self.stmt_depth >= MAX_STMT_DEPTH {
            return self.err(
                "syntax-statement-depth",
                format!("statements nest more than {MAX_STMT_DEPTH} levels deep"),
            );
        }
        self.stmt_depth += 1;
        let result = (|| {
            let span = self.expect_word(kw)?;
            let cond = self.expr()?;
            let then = self.required_block_or_brace(span, kw, |q| q.stmt(action))?;
            let mut otherwise = Vec::new();
            if self.peek_past_newlines_is("elif") {
                self.skip_newlines();
                otherwise = vec![self.stmt_if_kw(action, "elif")?];
            } else if self.peek_past_newlines_is("else") {
                self.skip_newlines();
                self.next();
                if self.at_ident("if") {
                    return self.err(
                        "syntax-legacy-else-if",
                        "`else if` was retired in Contract Slate v1 (LLP 1248): write `elif <cond>:`",
                    );
                } else if self.at_punct("{") {
                    return self.err(
                        "syntax-legacy-brace-block",
                        "braced `{ ... }` blocks were retired in Contract Slate v1 (LLP 1248): write `else:` with an indented block",
                    );
                } else {
                    self.eat_block_colon();
                    self.after_else("if")?;
                    otherwise = self.required_block(span, "else", |q| q.stmt(action))?;
                }
            }
            Ok(Stmt::If {
                cond,
                then,
                otherwise,
                span,
            })
        })();
        self.stmt_depth -= 1;
        result
    }

    /// Parse action `match` supporting both Option A′ indent and Option B `{ ... }`,
    /// dispatching Option `some`/`none` to `Stmt::Match` and multi-arm `Outcome`/enum
    /// patterns to `Stmt::MatchArms` (`LLP 1223.001` D1/D6).
    pub(super) fn stmt_match(&mut self, action: Span) -> R<Stmt> {
        let span = self.expect_word("match")?;
        let subject = self.expr()?;
        if self.is_enum_match_ahead() {
            let arms = self.block_or_brace(|p| {
                let case_span = if p.at_ident("case") {
                    p.next().span
                } else {
                    p.peek().span
                };
                let pattern = p.parse_match_pattern(case_span)?;
                let body = if p.at_punct("{") {
                    return p.err(
                        "syntax-legacy-brace-block",
                        "braced `{ ... }` match arms were retired in Contract Slate v1 (LLP 1248): write `Pattern:` with an indented body",
                    );
                } else {
                    p.eat_block_colon();
                    p.case_end(None, "statements")?;
                    p.block(|q| q.stmt(action))?
                };
                Ok(StmtMatchArm {
                    pattern,
                    body,
                    span: case_span,
                })
            })?;
            if arms.is_empty() {
                return Err(SyntaxError {
                    id: "syntax-enum-match",
                    message: "`match` must have at least one `case` arm".into(),
                    span,
                });
            }
            return Ok(Stmt::MatchArms {
                subject,
                outcome: None,
                arms,
                span,
            });
        }
        let mut some = None;
        let mut none = None;
        self.block_or_brace(|p| {
            let case_span = if p.at_ident("case") {
                p.next().span
            } else {
                p.peek().span
            };
            if p.at_ident("some") {
                if some.is_some() {
                    return duplicate("match arm", "some", case_span, span);
                }
                p.next();
                p.expect_punct("(")?;
                let var = p.named_ident(span)?;
                p.expect_punct(")")?;
                let arm_body = if p.at_punct("{") {
                    return p.err(
                        "syntax-legacy-brace-block",
                        "braced `{ ... }` match arms were retired in Contract Slate v1 (LLP 1248): write `some(x):` with an indented body",
                    );
                } else {
                    p.eat_block_colon();
                    p.case_end(Some(&var), "statements")?;
                    p.block(|q| q.stmt(action))?
                };
                some = Some((var, arm_body));
            } else {
                p.case_word("none")?;
                if none.is_some() {
                    return duplicate("match arm", "none", case_span, span);
                }
                let arm_body = if p.at_punct("{") {
                    return p.err(
                        "syntax-legacy-brace-block",
                        "braced `{ ... }` match arms were retired in Contract Slate v1 (LLP 1248): write `none:` with an indented body",
                    );
                } else {
                    p.eat_block_colon();
                    p.case_end(None, "statements")?;
                    p.block(|q| q.stmt(action))?
                };
                none = Some(arm_body);
            }
            Ok(())
        })?;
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
        Ok(Stmt::Match {
            subject,
            some,
            none,
            span,
        })
    }
}
