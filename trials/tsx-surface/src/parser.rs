//! Recursive-descent parser for the bounded-TSX trial authoring surface (LLP 1210.001 D1).
//! Produces `contract_syntax::File` directly so both surfaces share 100% of Exact's
//! type-checker, analyzer (`analyze-read-after-assign`), and Plan IR lowerer.

mod decls;
mod expr;
mod jsx;

use crate::compile::{ParsedTsx, RouteMeta};
use crate::error::TsxError;
use crate::lexer::{lex, Token, TokenKind};
use contract_syntax::{File, Span};

/// Parse a bounded-TSX source file into Exact's `contract_syntax::File` AST plus route metadata.
pub fn parse(src: &str) -> Result<ParsedTsx, Vec<TsxError>> {
    let tokens = lex(src)?;
    let mut parser = Parser {
        src,
        tokens,
        pos: 0,
        route_meta: Vec::new(),
        in_action: false,
    };
    let file = parser.parse_file()?;
    Ok(ParsedTsx {
        file,
        route_meta: parser.route_meta,
    })
}

pub(crate) struct Parser<'a> {
    pub(crate) src: &'a str,
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    pub(crate) route_meta: Vec<RouteMeta>,
    pub(crate) in_action: bool,
}

pub(crate) type PResult<T> = Result<T, TsxError>;

impl<'a> Parser<'a> {
    pub(crate) fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(crate) fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("lexer emits Eof"))
    }

    pub(crate) fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(crate) fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(crate) fn at_ident(&self, word: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(s) if s == word)
    }

    pub(crate) fn eat_ident(&mut self, word: &str) -> Option<Span> {
        if self.at_ident(word) {
            Some(self.advance().span)
        } else {
            None
        }
    }

    pub(crate) fn expect_ident(&mut self, what: &str) -> PResult<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok((name, tok.span))
            }
            _ => Err(TsxError::new(
                "tsx-expected-ident",
                format!("expected {what}, found `{:?}`", tok.kind),
                format!("provide a valid identifier for {what}"),
                tok.span,
            )),
        }
    }

    pub(crate) fn expect_str(&mut self, what: &str) -> PResult<(String, Span)> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Str(s) => {
                self.advance();
                Ok((s, tok.span))
            }
            _ => Err(TsxError::new(
                "tsx-expected-string",
                format!("expected string literal for {what}"),
                format!("wrap {what} in double quotes"),
                tok.span,
            )),
        }
    }

    pub(crate) fn expect(&mut self, expected: TokenKind, label: &str) -> PResult<Span> {
        let tok = self.peek().clone();
        if tok.kind == expected {
            self.advance();
            Ok(tok.span)
        } else {
            Err(TsxError::new(
                "tsx-expected-token",
                format!("expected `{label}`, found `{:?}`", tok.kind),
                format!("insert `{label}` here"),
                tok.span,
            ))
        }
    }

    pub(crate) fn eat(&mut self, expected: TokenKind) -> Option<Span> {
        if self.peek().kind == expected {
            Some(self.advance().span)
        } else {
            None
        }
    }

    pub(crate) fn eat_semi(&mut self) {
        self.eat(TokenKind::Semi);
    }

    /// Parse a hyphenated identifier such as `aria-label` or `background-color`.
    pub(crate) fn parse_hyphenated_ident(&mut self, what: &str) -> PResult<(String, Span)> {
        let (mut name, start_span) = self.expect_ident(what)?;
        let mut end_col = start_span.end_col;
        while matches!(self.peek().kind, TokenKind::Minus)
            && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
        {
            self.advance();
            let (part, span) = self.expect_ident(what)?;
            name.push('-');
            name.push_str(&part);
            end_col = span.end_col;
        }
        Ok((
            name,
            Span::at(
                start_span.line,
                start_span.col,
                end_col,
                start_span.source_id,
            ),
        ))
    }

    /// Check for refused dynamic JavaScript keywords with actionable P13 fixes.
    pub(crate) fn check_refused_keyword(&self, word: &str, span: Span) -> PResult<()> {
        match word {
            "eval" | "Function" => Err(TsxError::new(
                "tsx-no-eval",
                format!("dynamic code evaluation `{word}` is outside the static bounded-TSX subset"),
                "replace dynamic evaluation with a typed `derive`, `fn`, or `action`",
                span,
            )),
            "window" | "document" | "globalThis" => Err(TsxError::new(
                "tsx-no-ambient-global",
                format!("ambient browser global `{word}` is outside the static bounded-TSX subset"),
                "declare explicit `state`, `resource`, `routes`, or host commands instead of reading ambient globals",
                span,
            )),
            "for" | "while" | "do" => Err(TsxError::new(
                "tsx-no-imperative-loop",
                format!("imperative `{word}` loop is outside the static bounded-TSX subset"),
                "use keyed `{list.map((item) => <... key={item.id} />)}` in JSX or `map`/`filter`/`sortBy` in expressions",
                span,
            )),
            "try" | "catch" | "throw" | "finally" => Err(TsxError::new(
                "tsx-no-exceptions",
                format!("exception control flow `{word}` is outside the static bounded-TSX subset"),
                "handle fallible results with `option<T>`, `failed(resource)`, or tagged `enum` variants",
                span,
            )),
            "async" | "await" | "Promise" => Err(TsxError::new(
                "tsx-no-async-js",
                format!("untracked async construct `{word}` is outside the static bounded-TSX subset"),
                "declare `resource` and `mutation` with `send` so asynchronous work carries session/owner identity (P14)",
                span,
            )),
            "class" | "new" | "this" => Err(TsxError::new(
                "tsx-no-class-or-new",
                format!("object-oriented `{word}` construct is outside the static bounded-TSX subset"),
                "declare typed `shape`, `enum`, and `component` definitions instead",
                span,
            )),
            "var" => Err(TsxError::new(
                "tsx-no-var",
                "`var` declarations are outside the static bounded-TSX subset",
                "use `state` for reactive component state or immutable `let` inside an `action`",
                span,
            )),
            "any" | "unknown" => Err(TsxError::new(
                "tsx-no-any",
                format!("unguarded dynamic type `{word}` is outside the static bounded-TSX subset"),
                "replace with a concrete type (`string`, `number`, `bool`, `option<T>`, `T[]`, or a declared `shape`/`enum`)",
                span,
            )),
            _ => Ok(()),
        }
    }

    fn parse_file(&mut self) -> Result<File, Vec<TsxError>> {
        let mut file = File::default();
        let mut errors = Vec::new();
        while !self.at_eof() {
            // Optional `export` modifier on top-level declarations.
            self.eat_ident("export");
            let tok = self.peek().clone();
            let res = match &tok.kind {
                TokenKind::Ident(w) => match w.as_str() {
                    "routes" => self.parse_routes().map(|r| file.routes = Some(r)),
                    "shape" | "interface" => self.parse_shape().map(|s| file.shapes.push(s)),
                    "enum" => self.parse_enum().map(|e| file.enums.push(e)),
                    "source" => self.parse_source().map(|s| file.sources.push(s)),
                    "style" => self.parse_style().map(|s| file.styles.push(s)),
                    "fn" => self.parse_fn().map(|f| file.fns.push(f)),
                    "component" | "function" => {
                        self.parse_component().map(|c| file.components.push(c))
                    }
                    other => match self.check_refused_keyword(other, tok.span) {
                        Err(e) => Err(e),
                        Ok(()) => Err(TsxError::new(
                            "tsx-unexpected-top-level",
                            format!("unexpected top-level declaration `{other}`"),
                            "use `routes`, `shape`, `enum`, `source`, `style`, `fn`, or `component`",
                            tok.span,
                        )),
                    },
                },
                _ => Err(TsxError::new(
                    "tsx-unexpected-token",
                    format!("unexpected top-level token `{:?}`", tok.kind),
                    "start a top-level declaration (`component`, `routes`, `shape`, `enum`, `source`, `style`, or `fn`)",
                    tok.span,
                )),
            };
            if let Err(err) = res {
                errors.push(err);
                break;
            }
        }
        if errors.is_empty() {
            Ok(file)
        } else {
            Err(errors)
        }
    }
}
