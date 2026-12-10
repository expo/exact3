//! A test step's JSON value (a request's body), read from its tokens.

use super::*;

/// The deepest a step's JSON value may nest. Deeper input is refused before
/// it is read, so neither its parse nor a later walk of its text recurses
/// without bound.
const MAX_JSON_DEPTH: usize = 128;

impl Parser<'_> {
    /// A JSON value from its tokens, as JSON text: a request's body. Its
    /// brackets may span lines. `expected` keeps a number as written.
    pub(super) fn json_value(&mut self, expected: bool) -> R<String> {
        let mut out = String::new();
        self.json_value_into(&mut out, expected, 0)?;
        Ok(out)
    }

    /// Append one JSON value to `out`, `depth` brackets inside the outermost.
    fn json_value_into(&mut self, out: &mut String, expected: bool, depth: usize) -> R<()> {
        let token = self.next();
        match token.kind {
            TokenKind::Punct(open @ ("{" | "[")) => {
                if depth >= MAX_JSON_DEPTH {
                    return Err(SyntaxError {
                        id: "syntax-json-depth",
                        message: format!(
                            "a JSON value nests more than {MAX_JSON_DEPTH} levels deep"
                        ),
                        span: token.span,
                    });
                }
                let close = if open == "{" { "}" } else { "]" };
                out.push_str(open);
                let mut first = true;
                self.skip_newlines();
                while !self.eat_punct(close) {
                    if !first {
                        self.expect_punct(",")?;
                        out.push(',');
                        self.skip_newlines();
                    }
                    first = false;
                    if open == "{" {
                        out.push_str(&json_string(&self.str_lit("a key")?));
                        self.expect_punct(":")?;
                        out.push(':');
                        self.skip_newlines();
                    }
                    self.json_value_into(out, expected, depth + 1)?;
                    self.skip_newlines();
                }
                out.push_str(close);
            }
            TokenKind::Str(s) => out.push_str(&json_string(&s)),
            TokenKind::Number(_) if expected => out.push_str(self.number_spelling(token.span)),
            TokenKind::Number(n) => out.push_str(&format!("{n}")),
            TokenKind::Punct("-") if matches!(self.peek_kind(), TokenKind::Number(_)) => {
                out.push('-');
                self.json_value_into(out, expected, depth)?;
            }
            TokenKind::Ident(w) if w == "true" || w == "false" || w == "null" => out.push_str(&w),
            other => {
                return Err(SyntaxError {
                    id: "syntax-expected-step",
                    message: format!(
                        "a request's body is JSON (an object, a list, a string, a number, true, false or null), not {}",
                        describe(&other)
                    ),
                    span: token.span,
                })
            }
        }
        Ok(())
    }
}

/// A string as JSON writes it.
pub(super) fn json_string(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
