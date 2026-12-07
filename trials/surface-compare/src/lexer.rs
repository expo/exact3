//! A cursor over the trial surface's text. The parser asks it for one token
//! at a time, or for JSX text between tags, so the context decides how the
//! next bytes read. Lines are counted from 1 and columns are 1-based byte
//! columns, as Contract's spans are.

use crate::diag_map::Refusal;
use contract_syntax::Span;

/// One token.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    /// A template literal: its text parts and, for each `${…}`, where the
    /// expression starts.
    Template(Vec<Part>),
    Punct(&'static str),
    Eof,
}

/// A part of a template literal.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Expr(Mark),
}

/// A place in the text, to start a lexer from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pos: usize,
    line: u32,
    col: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

const PUNCT: &[&str] = &[
    "===", "!==", "...", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "=>", "++", "--", "+=",
    "-=", "(", ")", "{", "}", "[", "]", "<", ">", ",", ";", ":", ".", "?", "=", "+", "-", "*", "/",
    "%", "!", "|", "&",
];

#[derive(Clone)]
pub struct Lexer<'a> {
    text: &'a str,
    at: Mark,
}

impl<'a> Lexer<'a> {
    pub fn new(text: &'a str) -> Self {
        Lexer { text, at: Mark { pos: 0, line: 1, col: 1 } }
    }

    /// A lexer over the same text, from `mark`.
    pub fn from(text: &'a str, mark: Mark) -> Self {
        Lexer { text, at: mark }
    }

    pub fn mark(&self) -> Mark {
        self.at
    }

    pub fn reset(&mut self, mark: Mark) {
        self.at = mark;
    }

    /// The position of the next byte, as an empty span.
    pub fn here(&self) -> Span {
        Span::at(self.at.line, self.at.col, self.at.col, 0)
    }

    fn byte(&self, ahead: usize) -> u8 {
        *self.text.as_bytes().get(self.at.pos + ahead).unwrap_or(&0)
    }

    fn bump(&mut self) {
        if self.byte(0) == b'\n' {
            self.at.line += 1;
            self.at.col = 1;
        } else {
            self.at.col += 1;
        }
        self.at.pos += 1;
    }

    fn skip_trivia(&mut self) -> Result<(), Refusal> {
        loop {
            match (self.byte(0), self.byte(1)) {
                (b' ' | b'\t' | b'\r' | b'\n', _) => self.bump(),
                (b'/', b'/') => {
                    while !matches!(self.byte(0), b'\n' | 0) {
                        self.bump();
                    }
                }
                (b'/', b'*') => {
                    let start = self.here();
                    while !(self.byte(0) == b'*' && self.byte(1) == b'/') {
                        if self.byte(0) == 0 {
                            return Err(Refusal::new(
                                "tsx-lex",
                                "this comment is never closed with `*/`",
                                start,
                            ));
                        }
                        self.bump();
                    }
                    self.bump();
                    self.bump();
                }
                _ => return Ok(()),
            }
        }
    }

    /// The next token, without consuming it.
    pub fn peek(&self) -> Result<Token, Refusal> {
        self.clone().next()
    }

    pub fn next(&mut self) -> Result<Token, Refusal> {
        self.skip_trivia()?;
        let start = self.at;
        let span = |l: &Lexer| {
            Span::at(
                start.line,
                start.col,
                if l.at.line == start.line { l.at.col } else { start.col + 1 },
                0,
            )
        };
        let c = self.byte(0);
        let tok = match c {
            0 => Tok::Eof,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => {
                while matches!(self.byte(0), b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'$')
                {
                    self.bump();
                }
                Tok::Ident(self.text[start.pos..self.at.pos].to_string())
            }
            b'0'..=b'9' => {
                let mut point = false;
                while self.byte(0).is_ascii_digit()
                    || (self.byte(0) == b'.' && self.byte(1).is_ascii_digit() && !point)
                {
                    point |= self.byte(0) == b'.';
                    self.bump();
                }
                let malformed = self.byte(0) == b'.' && self.byte(1).is_ascii_digit();
                let n = self.text[start.pos..self.at.pos].parse().ok().filter(|_| !malformed);
                let at = Span::at(start.line, start.col, self.at.col, 0);
                let why = "a number has at most one decimal point: `1.25`";
                Tok::Num(n.ok_or_else(|| Refusal::new("tsx-lex", why, at))?)
            }
            b'"' | b'\'' => Tok::Str(self.string(c, start)?),
            b'`' => Tok::Template(self.template(start)?),
            _ => {
                let rest = &self.text[start.pos..];
                let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) else {
                    let ch = rest.chars().next().unwrap_or(' ');
                    return Err(Refusal::new(
                        "tsx-lex",
                        format!("unexpected `{ch}`"),
                        Span::at(start.line, start.col, start.col + 1, 0),
                    ));
                };
                for _ in 0..p.len() {
                    self.bump();
                }
                Tok::Punct(p)
            }
        };
        Ok(Token { tok, span: span(self) })
    }

    fn string(&mut self, quote: u8, start: Mark) -> Result<String, Refusal> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.byte(0) {
                0 | b'\n' => {
                    return Err(Refusal::new(
                        "tsx-lex",
                        "this string is never closed",
                        Span::at(start.line, start.col, start.col + 1, 0),
                    ));
                }
                b'\\' => out.push(self.escape()?),
                c if c == quote => {
                    self.bump();
                    return Ok(out);
                }
                _ => {
                    let ch = self.text[self.at.pos..].chars().next().expect("a character");
                    for _ in 0..ch.len_utf8() {
                        self.bump();
                    }
                    out.push(ch);
                }
            }
        }
    }

    /// A template literal's parts. An expression part is skipped here by
    /// its balanced braces; the parser reads it from its mark.
    fn template(&mut self, start: Mark) -> Result<Vec<Part>, Refusal> {
        self.bump();
        let unclosed = || {
            Refusal::new(
                "tsx-lex",
                "this template literal is never closed with a backtick",
                Span::at(start.line, start.col, start.col + 1, 0),
            )
        };
        let (mut parts, mut text) = (Vec::new(), String::new());
        loop {
            match (self.byte(0), self.byte(1)) {
                (0, _) => return Err(unclosed()),
                (b'`', _) => {
                    self.bump();
                    break;
                }
                (b'\\', _) => text.push(self.escape()?),
                (b'$', b'{') => {
                    self.bump();
                    self.bump();
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(Part::Expr(self.at));
                    let mut depth = 0;
                    loop {
                        match self.byte(0) {
                            0 => return Err(unclosed()),
                            b'{' => depth += 1,
                            b'}' if depth == 0 => break,
                            b'}' => depth -= 1,
                            b'"' | b'\'' => {
                                let q = self.byte(0);
                                self.string(q, self.at)?;
                                continue;
                            }
                            _ => {}
                        }
                        self.bump();
                    }
                    self.bump();
                }
                _ => {
                    let ch = self.text[self.at.pos..].chars().next().expect("a character");
                    for _ in 0..ch.len_utf8() {
                        self.bump();
                    }
                    text.push(ch);
                }
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(parts)
    }

    /// After a backslash: the character it stands for. The next character is
    /// read whole, so an escape before a multi-byte character is refused at
    /// its place rather than split.
    fn escape(&mut self) -> Result<char, Refusal> {
        let at = self.here();
        self.bump();
        let ch = self.text[self.at.pos..].chars().next().unwrap_or('\0');
        let out = match ch {
            'n' => '\n',
            't' => '\t',
            '\\' | '"' | '\'' | '`' | '$' | '{' | '}' => ch,
            '\0' => return Err(Refusal::new("tsx-lex", "this string is never closed", at)),
            other => {
                return Err(Refusal::new(
                    "tsx-lex",
                    format!("`\\{other}` is no escape: write `{other}` itself, or one of `\\n`, `\\t`, `\\\\`, `\\\"`"),
                    Span::at(at.line, at.col, at.col + 1 + other.len_utf8() as u32, 0),
                ))
            }
        };
        for _ in 0..ch.len_utf8() {
            self.bump();
        }
        Ok(out)
    }

    /// JSX text up to the next `<` or `{`, as written, and where it starts.
    pub fn jsx_text(&mut self) -> (String, Span) {
        let start = self.here();
        let from = self.at.pos;
        while !matches!(self.byte(0), b'<' | b'{' | 0) {
            self.bump();
        }
        (self.text[from..self.at.pos].to_string(), start)
    }
}
