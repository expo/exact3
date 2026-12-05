//! Lexer for the bounded-TSX trial authoring surface (LLP 1210.001 D1).
//! Preserves exact 1-based `(line, col, end_col)` spans for P19 provenance.

use crate::error::TsxError;
use contract_syntax::Span;

/// A single lexical token with its source span and byte range.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    /// Token kind and payload.
    pub kind: TokenKind,
    /// 1-based source location.
    pub span: Span,
    /// Start byte offset in source.
    pub start: usize,
    /// Exclusive end byte offset in source.
    pub end: usize,
}

/// A part inside a template string literal.
#[derive(Debug, Clone, PartialEq)]
pub enum RawTemplatePart {
    /// Literal text chunk.
    Text(String),
    /// Raw expression source inside `${...}` and its starting span.
    Expr(String, Span),
}

/// Token kinds recognized by the bounded-TSX parser.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    /// Identifier or keyword.
    Ident(String),
    /// Numeric literal.
    Number(f64, String),
    /// Double- or single-quoted string literal.
    Str(String),
    /// Backtick template literal.
    Template(Vec<RawTemplatePart>),
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `</`
    LtSlash,
    /// `/>`
    SlashGt,
    /// `=>`
    FatArrow,
    /// `===` or `==`
    EqEq,
    /// `!==` or `!=`
    BangEq,
    /// `=`
    Eq,
    /// `&&`
    AmpAmp,
    /// `||`
    PipePipe,
    /// `!`
    Bang,
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,
    /// `?`
    Question,
    /// `:`
    Colon,
    /// `;`
    Semi,
    /// `,`
    Comma,
    /// `.`
    Dot,
    /// `...` (refused as dynamic spread in static subset)
    DotDotDot,
    /// Raw apostrophe inside JSX text (e.g. `couldn't`).
    Apostrophe,
    /// End of input.
    Eof,
}

/// Lex `src` into a token stream terminating with `TokenKind::Eof`.
pub fn lex(src: &str) -> Result<Vec<Token>, Vec<TsxError>> {
    let mut lexer = Lexer::new(src, 1, 1);
    lexer.lex_all()
}

/// Lex an embedded expression string starting at `(base_line, base_col)`.
pub fn lex_at(src: &str, base_line: u32, base_col: u32) -> Result<Vec<Token>, Vec<TsxError>> {
    let mut lexer = Lexer::new(src, base_line, base_col);
    lexer.lex_all()
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: u32,
    col: u32,
    errors: Vec<TsxError>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, line: u32, col: u32) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line,
            col,
            errors: Vec::new(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn advance(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() {
                    self.advance();
                } else {
                    break;
                }
            }
            if self.peek() == Some(b'/') && self.peek_at(1) == Some(b'/') {
                while let Some(b) = self.advance() {
                    if b == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.peek() == Some(b'/') && self.peek_at(1) == Some(b'*') {
                let start_line = self.line;
                let start_col = self.col;
                self.advance();
                self.advance();
                let mut closed = false;
                while self.pos < self.bytes.len() {
                    if self.peek() == Some(b'*') && self.peek_at(1) == Some(b'/') {
                        self.advance();
                        self.advance();
                        closed = true;
                        break;
                    }
                    self.advance();
                }
                if !closed {
                    self.errors.push(TsxError::new(
                        "tsx-unterminated-comment",
                        "unterminated block comment",
                        "close the comment with `*/`",
                        Span::at(start_line, start_col, start_col + 2, 0),
                    ));
                }
                continue;
            }
            break;
        }
    }

    fn lex_all(&mut self) -> Result<Vec<Token>, Vec<TsxError>> {
        let mut out = Vec::new();
        loop {
            self.skip_ws_and_comments();
            let line = self.line;
            let col = self.col;
            let start = self.pos;
            let Some(b) = self.peek() else {
                out.push(Token {
                    kind: TokenKind::Eof,
                    span: Span::at(line, col, col, 0),
                    start,
                    end: start,
                });
                break;
            };
            let push = |out: &mut Vec<Token>, kind: TokenKind, end_col: u32, end: usize| {
                out.push(Token {
                    kind,
                    span: Span::at(line, col, end_col, 0),
                    start,
                    end,
                });
            };
            match b {
                b'{' => {
                    self.advance();
                    push(&mut out, TokenKind::LBrace, col + 1, self.pos);
                }
                b'}' => {
                    self.advance();
                    push(&mut out, TokenKind::RBrace, col + 1, self.pos);
                }
                b'(' => {
                    self.advance();
                    push(&mut out, TokenKind::LParen, col + 1, self.pos);
                }
                b')' => {
                    self.advance();
                    push(&mut out, TokenKind::RParen, col + 1, self.pos);
                }
                b'[' => {
                    self.advance();
                    push(&mut out, TokenKind::LBracket, col + 1, self.pos);
                }
                b']' => {
                    self.advance();
                    push(&mut out, TokenKind::RBracket, col + 1, self.pos);
                }
                b'?' => {
                    self.advance();
                    push(&mut out, TokenKind::Question, col + 1, self.pos);
                }
                b':' => {
                    self.advance();
                    push(&mut out, TokenKind::Colon, col + 1, self.pos);
                }
                b';' => {
                    self.advance();
                    push(&mut out, TokenKind::Semi, col + 1, self.pos);
                }
                b',' => {
                    self.advance();
                    push(&mut out, TokenKind::Comma, col + 1, self.pos);
                }
                b'+' => {
                    self.advance();
                    push(&mut out, TokenKind::Plus, col + 1, self.pos);
                }
                b'-' => {
                    self.advance();
                    push(&mut out, TokenKind::Minus, col + 1, self.pos);
                }
                b'*' => {
                    self.advance();
                    push(&mut out, TokenKind::Star, col + 1, self.pos);
                }
                b'%' => {
                    self.advance();
                    push(&mut out, TokenKind::Percent, col + 1, self.pos);
                }
                b'.' => {
                    if self.peek_at(1) == Some(b'.') && self.peek_at(2) == Some(b'.') {
                        self.advance();
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::DotDotDot, col + 3, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Dot, col + 1, self.pos);
                    }
                }
                b'/' => {
                    if self.peek_at(1) == Some(b'>') {
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::SlashGt, col + 2, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Slash, col + 1, self.pos);
                    }
                }
                b'<' => {
                    if self.peek_at(1) == Some(b'/') {
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::LtSlash, col + 2, self.pos);
                    } else if self.peek_at(1) == Some(b'=') {
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::Le, col + 2, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Lt, col + 1, self.pos);
                    }
                }
                b'>' => {
                    if self.peek_at(1) == Some(b'=') {
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::Ge, col + 2, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Gt, col + 1, self.pos);
                    }
                }
                b'=' => {
                    if self.peek_at(1) == Some(b'>') {
                        self.advance();
                        self.advance();
                        push(&mut out, TokenKind::FatArrow, col + 2, self.pos);
                    } else if self.peek_at(1) == Some(b'=') {
                        self.advance();
                        self.advance();
                        let mut len = 2;
                        if self.peek() == Some(b'=') {
                            self.advance();
                            len = 3;
                        }
                        push(&mut out, TokenKind::EqEq, col + len, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Eq, col + 1, self.pos);
                    }
                }
                b'!' => {
                    if self.peek_at(1) == Some(b'=') {
                        self.advance();
                        self.advance();
                        let mut len = 2;
                        if self.peek() == Some(b'=') {
                            self.advance();
                            len = 3;
                        }
                        push(&mut out, TokenKind::BangEq, col + len, self.pos);
                    } else {
                        self.advance();
                        push(&mut out, TokenKind::Bang, col + 1, self.pos);
                    }
                }
                b'&' if self.peek_at(1) == Some(b'&') => {
                    self.advance();
                    self.advance();
                    push(&mut out, TokenKind::AmpAmp, col + 2, self.pos);
                }
                b'|' if self.peek_at(1) == Some(b'|') => {
                    self.advance();
                    self.advance();
                    push(&mut out, TokenKind::PipePipe, col + 2, self.pos);
                }
                b'"' => {
                    if let Some(tok) = self.lex_string(b'"', line, col, start) {
                        out.push(tok);
                    }
                }
                b'\'' => {
                    let prev_is_alnum = self
                        .pos
                        .checked_sub(1)
                        .and_then(|p| self.bytes.get(p))
                        .is_some_and(|c| c.is_ascii_alphanumeric());
                    if prev_is_alnum {
                        self.advance();
                        push(&mut out, TokenKind::Apostrophe, col + 1, self.pos);
                    } else if let Some(tok) = self.lex_string(b'\'', line, col, start) {
                        out.push(tok);
                    }
                }
                b'`' => {
                    if let Some(tok) = self.lex_template(line, col, start) {
                        out.push(tok);
                    }
                }
                b'0'..=b'9' => {
                    out.push(self.lex_number(line, col, start));
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    out.push(self.lex_ident(line, col, start));
                }
                other => {
                    self.advance();
                    self.errors.push(TsxError::new(
                        "tsx-unexpected-char",
                        format!("unexpected character `{}`", other as char),
                        "remove this character or use a valid bounded-TSX construct",
                        Span::at(line, col, col + 1, 0),
                    ));
                }
            }
        }
        if self.errors.is_empty() {
            Ok(out)
        } else {
            Err(std::mem::take(&mut self.errors))
        }
    }

    fn lex_string(&mut self, quote: u8, line: u32, col: u32, start: usize) -> Option<Token> {
        self.advance(); // opening quote
        let mut s = String::new();
        while let Some(b) = self.peek() {
            if b == quote {
                self.advance();
                return Some(Token {
                    kind: TokenKind::Str(s),
                    span: Span::at(line, col, self.col, 0),
                    start,
                    end: self.pos,
                });
            }
            if b == b'\\' {
                self.advance();
                match self.advance() {
                    Some(b'n') => s.push('\n'),
                    Some(b't') => s.push('\t'),
                    Some(b'r') => s.push('\r'),
                    Some(b'\\') => s.push('\\'),
                    Some(b'"') => s.push('"'),
                    Some(b'\'') => s.push('\''),
                    Some(other) => s.push(other as char),
                    None => break,
                }
            } else {
                let ch = self.src[self.pos..].chars().next()?;
                for _ in 0..ch.len_utf8() {
                    self.advance();
                }
                s.push(ch);
            }
        }
        self.errors.push(TsxError::new(
            "tsx-unterminated-string",
            "unterminated string literal",
            format!("close the string with `{}`", quote as char),
            Span::at(line, col, self.col, 0),
        ));
        None
    }

    fn lex_template(&mut self, line: u32, col: u32, start: usize) -> Option<Token> {
        self.advance(); // opening `
        let mut parts = Vec::new();
        let mut text = String::new();
        while let Some(b) = self.peek() {
            if b == b'`' {
                self.advance();
                if !text.is_empty() {
                    parts.push(RawTemplatePart::Text(text));
                }
                return Some(Token {
                    kind: TokenKind::Template(parts),
                    span: Span::at(line, col, self.col, 0),
                    start,
                    end: self.pos,
                });
            }
            if b == b'$' && self.peek_at(1) == Some(b'{') {
                if !text.is_empty() {
                    parts.push(RawTemplatePart::Text(std::mem::take(&mut text)));
                }
                self.advance();
                self.advance();
                let expr_line = self.line;
                let expr_col = self.col;
                let expr_start = self.pos;
                let mut depth = 1usize;
                while let Some(eb) = self.peek() {
                    if eb == b'{' {
                        depth += 1;
                        self.advance();
                    } else if eb == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            let raw = self.src[expr_start..self.pos].to_owned();
                            let end_col = self.col;
                            self.advance();
                            parts.push(RawTemplatePart::Expr(
                                raw,
                                Span::at(expr_line, expr_col, end_col, 0),
                            ));
                            break;
                        }
                        self.advance();
                    } else if eb == b'"' || eb == b'\'' {
                        let q = eb;
                        self.advance();
                        while let Some(sb) = self.advance() {
                            if sb == b'\\' {
                                self.advance();
                            } else if sb == q {
                                break;
                            }
                        }
                    } else {
                        self.advance();
                    }
                }
                if depth != 0 {
                    self.errors.push(TsxError::new(
                        "tsx-unterminated-template",
                        "unterminated `${...}` interpolation in template literal",
                        "close the interpolation with `}` and terminate the template with `` ` ``",
                        Span::at(line, col, self.col, 0),
                    ));
                    return None;
                }
            } else if b == b'\\' {
                self.advance();
                match self.advance() {
                    Some(b'n') => text.push('\n'),
                    Some(b't') => text.push('\t'),
                    Some(b'\\') => text.push('\\'),
                    Some(b'`') => text.push('`'),
                    Some(b'$') => text.push('$'),
                    Some(other) => text.push(other as char),
                    None => break,
                }
            } else {
                let ch = self.src[self.pos..].chars().next()?;
                for _ in 0..ch.len_utf8() {
                    self.advance();
                }
                text.push(ch);
            }
        }
        self.errors.push(TsxError::new(
            "tsx-unterminated-template",
            "unterminated template literal",
            "close the template string with `` ` ``",
            Span::at(line, col, self.col, 0),
        ));
        None
    }

    fn lex_number(&mut self, line: u32, col: u32, start: usize) -> Token {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.advance();
        }
        if self.peek() == Some(b'.') && matches!(self.peek_at(1), Some(b'0'..=b'9')) {
            self.advance();
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.advance();
            }
        }
        let raw = self.src[start..self.pos].to_owned();
        let value = raw.parse::<f64>().unwrap_or(0.0);
        Token {
            kind: TokenKind::Number(value, raw),
            span: Span::at(line, col, self.col, 0),
            start,
            end: self.pos,
        }
    }

    fn lex_ident(&mut self, line: u32, col: u32, start: usize) -> Token {
        while matches!(
            self.peek(),
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_')
        ) {
            self.advance();
        }
        let raw = self.src[start..self.pos].to_owned();
        Token {
            kind: TokenKind::Ident(raw),
            span: Span::at(line, col, self.col, 0),
            start,
            end: self.pos,
        }
    }
}
