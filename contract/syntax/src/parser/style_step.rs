//! `style Name[(params)]` block lines (including leading `style=...` composition,
//! `LLP 1217.003` S2) and vNext test step parsing (`LLP 1217.000` D2/D6).

use super::{describe, Parser, R};
use crate::ast::{Attr, Step};
use crate::lexer::TokenKind;
use crate::Span;

impl Parser<'_> {
    /// Parse one line inside a `style Name[(params)]` block, permitting at most one leading
    /// `style=...` composition line (`LLP 1217.003` S2).
    pub(super) fn style_block_line(
        &mut self,
        owner: &str,
        parameterized: bool,
        attrs: &mut Vec<Attr>,
    ) -> R<()> {
        if self.at_part() {
            return self.part(&format!("`{owner}`"), true, attrs);
        }
        if self.at_state() {
            return self.state_part(&format!("`{owner}`"), true, attrs);
        }
        let is_style_compose = matches!(
            (self.peek_kind(), self.peek2()),
            (TokenKind::Ident(w), TokenKind::Punct("=")) if w == "style"
        );
        if is_style_compose {
            if !attrs.is_empty() && !attrs.iter().any(|a| a.name == "style") {
                return self.err(
                    "syntax-style-compose-order",
                    format!("`style=...` composition must be the first line of `{owner}`"),
                );
            }
            attrs.extend(self.style_expr_line(owner)?);
            return Ok(());
        }
        if parameterized {
            attrs.extend(self.style_expr_line(owner)?);
        } else {
            attrs.extend(self.literal_line(owner)?);
        }
        Ok(())
    }

    /// Parse a style row inside a parameterized `style Name(params)` block (or leading `style=`
    /// composition line), allowing expressions (`LLP 1217.000` D5 §3, `LLP 1217.003` S2).
    pub(super) fn style_expr_line(&mut self, owner: &str) -> R<Vec<Attr>> {
        let mut attrs = Vec::new();
        while !matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
        ) {
            let (aname, aspan) = match (self.peek_kind().clone(), self.peek2().clone()) {
                (TokenKind::Ident(n), TokenKind::Punct("=")) => (n, self.next().span),
                (other, _) => {
                    return self.err(
                        "syntax-expected-attr",
                        format!(
                            "expected `attr = expr` in `{owner}`, found {}",
                            describe(&other)
                        ),
                    )
                }
            };
            self.next();
            self.unquoted_percent(&aname)?;
            let value = self.attr_value()?;
            self.unquoted_unit(&aname, &value)?;
            self.record_extent(aspan);
            attrs.push(Attr {
                name: aname,
                value,
                span: aspan,
                written: true,
            });
        }
        if matches!(self.peek_kind(), TokenKind::Newline) {
            self.newline()?;
        }
        Ok(attrs)
    }

    /// Collapsed typed vNext test steps (`LLP 1217.000` D2/D6):
    /// - `advance <ms>` / `advance settle` / `advance data` -> `Step::Clock`
    /// - `replay <seed>` -> `Step::Seed`
    /// - `world viewport=1200x800` | `world locale="fr-FR"` | `world seed=42` | `world time-zone="..."`
    pub(super) fn vnext_step(&mut self, word: &str, span: Span) -> R<Step> {
        match word {
            "advance" => {
                let arg = match self.peek_kind().clone() {
                    TokenKind::Number(n) => {
                        self.next();
                        format!("+{n}")
                    }
                    TokenKind::Ident(w) if w == "settle" || w == "data" => {
                        self.next();
                        w
                    }
                    other => {
                        return self.err(
                            "syntax-expected-step",
                            format!(
                                "`advance` takes milliseconds, `settle`, or `data`, found {}",
                                describe(&other)
                            ),
                        )
                    }
                };
                Ok(Step::Clock { arg, span })
            }
            "replay" => {
                let seed = self.step_number("a replay seed (whole number)")?;
                if seed.fract() != 0.0 || !(0.0..=4_294_967_295.0).contains(&seed) {
                    return self.err(
                        "syntax-expected-step",
                        "`replay` takes a whole seed from 0 through 4294967295",
                    );
                }
                Ok(Step::Seed { seed, span })
            }
            "world" => {
                let (key, _) = self.ident()?;
                self.expect_punct("=")?;
                match key.as_str() {
                    "viewport" => {
                        let width = self.step_number("viewport width, e.g. 1200x800")?;
                        let height = match self.peek_kind().clone() {
                            TokenKind::Ident(w)
                                if w.starts_with('x') && w[1..].parse::<u32>().is_ok() =>
                            {
                                self.next();
                                w[1..].parse::<u32>().unwrap_or_default() as f64
                            }
                            other => {
                                return self.err(
                                    "syntax-expected-step",
                                    format!(
                                        "`world viewport=` takes WxH (e.g. 1200x800), found {}",
                                        describe(&other)
                                    ),
                                )
                            }
                        };
                        Ok(Step::Size {
                            width,
                            height,
                            span,
                        })
                    }
                    "locale" => Ok(Step::Locale {
                        tag: self.str_lit("a BCP 47 locale tag")?,
                        span,
                    }),
                    "time-zone" => Ok(Step::TimeZone {
                        zone: self.str_lit("an IANA time zone")?,
                        span,
                    }),
                    "seed" => Ok(Step::Seed {
                        seed: self.step_number("a whole seed")?,
                        span,
                    }),
                    other => self.err(
                        "syntax-expected-step",
                        format!("unknown `world` key `{other}` (use `viewport`, `locale`, `time-zone`, or `seed`)"),
                    ),
                }
            }
            _ => unreachable!(),
        }
    }
}
