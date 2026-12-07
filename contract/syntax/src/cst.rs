//! Byte-exact lossless Concrete Syntax Tree (CST) for Contract (LLP 1218.000 D3,
//! LLP 1172.013 step 16, LLP 1209.009 D3).
//!
//! Preserves every byte of source text — whitespace, indentation, newlines,
//! `//` comments, slashdash `/-`, delimiters (`()[]{}`), exact number/unit
//! spellings, string escapes, and template interpolations — so that
//! `parse_cst(src).text() == src` holds for every input, valid or incomplete.
//!
//! Also provides deterministic edit-geometry classifiers used by the Wave 3C
//! Option A′ (repaired indentation) vs. Option B (`{ ... }` braces) study.

/// Syntactic category of a lossless CST token or composite node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxKind {
    /// Whole source file root.
    Root,
    /// Top-level or nested block delimited by indentation or `{ ... }`.
    Block,
    /// Parenthesized argument or expression list `(...)`.
    ParenGroup,
    /// Bracketed list or style array `[...]`.
    BracketGroup,
    /// Brace-delimited child, control, style, or import group `{...}`.
    BraceGroup,
    /// A single logical line / item inside a block.
    Line,
    /// Horizontal spaces or tabs.
    Whitespace,
    /// `\n` or `\r\n` line ending.
    Newline,
    /// `// ...` single-line comment (without trailing newline).
    Comment,
    /// Slashdash `/-` single-node/attribute disable prefix.
    Slashdash,
    /// Identifier or keyword (including hyphenated CSS/ARIA keys).
    Ident,
    /// Numeric literal, optionally carrying a physical unit suffix (`14px`, `300ms`, `100%`).
    Number,
    /// Double-quoted string literal (raw source spelling preserved).
    Str,
    /// Backtick template literal (raw source spelling preserved).
    Template,
    /// Hex color literal (`#1C1B19`).
    HexColor,
    /// Section or slot marker (`@header`, `@grid`, `@rows`).
    AtIdent,
    /// Operator or punctuation token (`(`, `)`, `{`, `}`, `[`, `]`, `=>`, `??`, `?.`, `===`, etc.).
    Punct,
    /// Any unrecognized byte sequence preserved losslessly for error recovery.
    Error,
}

/// One lossless leaf token with exact byte offsets into the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstToken {
    /// Token category.
    pub kind: SyntaxKind,
    /// Exact original source text slice.
    pub text: String,
    /// Inclusive UTF-8 byte offset in source.
    pub start: usize,
    /// Exclusive UTF-8 byte offset in source.
    pub end: usize,
    /// 1-based line number of `start`.
    pub line: u32,
    /// 1-based byte column of `start`.
    pub col: u32,
}

/// Child element of a [`CstNode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CstChild {
    /// A leaf token (including trivia).
    Token(CstToken),
    /// A composite syntax node.
    Node(CstNode),
}

/// A lossless green CST node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstNode {
    /// Node category.
    pub kind: SyntaxKind,
    /// Stable structural address within its file (`path/index`).
    pub address: String,
    /// Ordered children (tokens + nested nodes) covering every byte in `[start, end)`.
    pub children: Vec<CstChild>,
    /// Inclusive UTF-8 byte offset.
    pub start: usize,
    /// Exclusive UTF-8 byte offset.
    pub end: usize,
}

impl CstNode {
    /// Reconstruct exact source text by concatenating all leaf tokens.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.end.saturating_sub(self.start));
        self.write_text(&mut out);
        out
    }

    fn write_text(&self, out: &mut String) {
        for child in &self.children {
            match child {
                CstChild::Token(t) => out.push_str(&t.text),
                CstChild::Node(n) => n.write_text(out),
            }
        }
    }

    /// Count leaf tokens in this subtree.
    pub fn token_count(&self) -> usize {
        self.children
            .iter()
            .map(|c| match c {
                CstChild::Token(_) => 1,
                CstChild::Node(n) => n.token_count(),
            })
            .sum()
    }

    /// Count composite nodes in this subtree (including `self`).
    pub fn node_count(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(|c| match c {
                CstChild::Token(_) => 0,
                CstChild::Node(n) => n.node_count(),
            })
            .sum::<usize>()
    }

    /// Whether every brace/paren/bracket group in this CST closed cleanly.
    pub fn is_balanced(&self) -> bool {
        fn check(node: &CstNode) -> bool {
            let ok = match node.kind {
                SyntaxKind::ParenGroup => {
                    matches!(node.children.first(), Some(CstChild::Token(t)) if t.text == "(")
                        && matches!(node.children.last(), Some(CstChild::Token(t)) if t.text == ")")
                }
                SyntaxKind::BracketGroup => {
                    matches!(node.children.first(), Some(CstChild::Token(t)) if t.text == "[")
                        && matches!(node.children.last(), Some(CstChild::Token(t)) if t.text == "]")
                }
                SyntaxKind::BraceGroup => {
                    matches!(node.children.first(), Some(CstChild::Token(t)) if t.text == "{")
                        && matches!(node.children.last(), Some(CstChild::Token(t)) if t.text == "}")
                }
                _ => true,
            };
            ok && node.children.iter().all(|c| match c {
                CstChild::Token(_) => true,
                CstChild::Node(n) => check(n),
            })
        }
        check(self)
    }

    /// Find the deepest node covering UTF-8 byte `offset`.
    pub fn node_at(&self, offset: usize) -> Option<&CstNode> {
        if offset < self.start || offset > self.end {
            return None;
        }
        for child in &self.children {
            if let CstChild::Node(n) = child {
                if let Some(found) = n.node_at(offset) {
                    return Some(found);
                }
            }
        }
        Some(self)
    }
}

/// Tokenize `src` into a byte-exact stream of lossless [`CstToken`]s.
pub fn lex_cst(src: &str) -> Vec<CstToken> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;

    let advance_pos = |text: &str, line: &mut u32, col: &mut u32| {
        for ch in text.chars() {
            if ch == '\n' {
                *line += 1;
                *col = 1;
            } else {
                *col += ch.len_utf8() as u32;
            }
        }
    };

    while pos < bytes.len() {
        let start = pos;
        let s_line = line;
        let s_col = col;
        let b = bytes[pos];

        let kind = if b == b'\n' {
            pos += 1;
            SyntaxKind::Newline
        } else if b == b'\r' {
            pos += if bytes.get(pos + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            SyntaxKind::Newline
        } else if b == b' ' || b == b'\t' {
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            SyntaxKind::Whitespace
        } else if b == b'/' && bytes.get(pos + 1) == Some(&b'/') {
            while pos < bytes.len() && !matches!(bytes[pos], b'\n' | b'\r') {
                pos += 1;
            }
            SyntaxKind::Comment
        } else if b == b'/' && bytes.get(pos + 1) == Some(&b'-') {
            pos += 2;
            SyntaxKind::Slashdash
        } else if b == b'"' {
            pos += 1;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                    pos += 1 + src[pos + 1..].chars().next().map_or(1, char::len_utf8);
                } else if bytes[pos] == b'"' {
                    pos += 1;
                    break;
                } else if matches!(bytes[pos], b'\n' | b'\r') {
                    break;
                } else {
                    pos += src[pos..].chars().next().map_or(1, char::len_utf8);
                }
            }
            SyntaxKind::Str
        } else if b == b'`' {
            pos = crate::lexer::template_literal_end(src, start).map_or(bytes.len(), |end| end + 1);
            SyntaxKind::Template
        } else if b == b'#' {
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_hexdigit() {
                pos += 1;
            }
            SyntaxKind::HexColor
        } else if b == b'@'
            && bytes
                .get(pos + 1)
                .is_some_and(|n| (*n as char).is_ascii_alphabetic())
        {
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'-'))
            {
                pos += 1;
            }
            SyntaxKind::AtIdent
        } else if b.is_ascii_digit() {
            while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
            if bytes.get(pos) == Some(&b'.') && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit) {
                pos += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
            }
            if matches!(bytes.get(pos), Some(b'e' | b'E')) {
                let sign = usize::from(matches!(bytes.get(pos + 1), Some(b'+' | b'-')));
                if bytes.get(pos + 1 + sign).is_some_and(u8::is_ascii_digit) {
                    pos += 1 + sign;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        pos += 1;
                    }
                }
            }
            // Optional physical unit suffix (`px`, `%`, `ms`, `s`, `deg`, `rem`, `em`, `vh`, `vw`).
            if bytes.get(pos) == Some(&b'%') {
                pos += 1;
            } else if bytes.get(pos).is_some_and(u8::is_ascii_alphabetic) {
                let unit_start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_alphabetic() {
                    pos += 1;
                }
                if !is_known_unit(&src[unit_start..pos]) {
                    pos = unit_start;
                }
            }
            SyntaxKind::Number
        } else if b.is_ascii_alphabetic() || b == b'_' {
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric()
                    || bytes[pos] == b'_'
                    || (bytes[pos] == b'-'
                        && bytes.get(pos + 1).is_some_and(u8::is_ascii_alphabetic)))
            {
                pos += 1;
            }
            SyntaxKind::Ident
        } else if let Some(p) = match_cst_punct(&src[pos..]) {
            pos += p.len();
            SyntaxKind::Punct
        } else {
            pos += src[pos..].chars().next().map_or(1, char::len_utf8);
            SyntaxKind::Error
        };

        let slice = &src[start..pos];
        advance_pos(slice, &mut line, &mut col);
        out.push(CstToken {
            kind,
            text: slice.to_string(),
            start,
            end: pos,
            line: s_line,
            col: s_col,
        });
    }

    out
}

/// Physical units admitted by Contract vNext (LLP 1218.000 D3).
pub fn is_known_unit(unit: &str) -> bool {
    matches!(
        unit,
        "px" | "ms" | "s" | "deg" | "rem" | "em" | "vh" | "vw" | "dvh" | "dvw" | "fr" | "ch"
    )
}

fn match_cst_punct(rest: &str) -> Option<&'static str> {
    const OPS: &[&str] = &[
        "===", "!==", "..=", "..", "??", "?.", "==", "!=", "<=", ">=", "&&", "||", "=>", "->",
        "::", "(", ")", "{", "}", "[", "]", ",", ":", ";", "?", ".", "=", "+", "-", "*", "/", "%",
        "<", ">", "!", "&", "|", "@",
    ];
    OPS.iter().copied().find(|op| rest.starts_with(op))
}

/// Parse `src` into a lossless hierarchical [`CstNode`] grouping `()`, `[]`,
/// and `{}` recursively while preserving every byte of trivia.
pub fn parse_cst(src: &str) -> CstNode {
    let tokens = lex_cst(src);
    let mut idx = 0usize;
    let children = parse_group(&tokens, &mut idx, None, "root");
    CstNode {
        kind: SyntaxKind::Root,
        address: "root".into(),
        children,
        start: 0,
        end: src.len(),
    }
}

fn parse_group(
    tokens: &[CstToken],
    idx: &mut usize,
    close: Option<&str>,
    prefix: &str,
) -> Vec<CstChild> {
    let mut out = Vec::new();
    let mut group_seq = 0usize;
    while *idx < tokens.len() {
        let tok = &tokens[*idx];
        if let Some(c) = close {
            if tok.kind == SyntaxKind::Punct && tok.text == c {
                out.push(CstChild::Token(tok.clone()));
                *idx += 1;
                break;
            }
        }
        if tok.kind == SyntaxKind::Punct && matches!(tok.text.as_str(), "(" | "[" | "{") {
            let (kind, closer) = match tok.text.as_str() {
                "(" => (SyntaxKind::ParenGroup, ")"),
                "[" => (SyntaxKind::BracketGroup, "]"),
                _ => (SyntaxKind::BraceGroup, "}"),
            };
            let start = tok.start;
            let addr = format!("{prefix}/{group_seq}");
            group_seq += 1;
            let open = tok.clone();
            *idx += 1;
            let mut inner = vec![CstChild::Token(open)];
            inner.extend(parse_group(tokens, idx, Some(closer), &addr));
            let end = inner.last().map_or(start, |c| match c {
                CstChild::Token(t) => t.end,
                CstChild::Node(n) => n.end,
            });
            out.push(CstChild::Node(CstNode {
                kind,
                address: addr,
                children: inner,
                start,
                end,
            }));
            continue;
        }
        out.push(CstChild::Token(tok.clone()));
        *idx += 1;
    }
    out
}

/// Metrics produced by the Wave 3C edit-geometry comparator (`LLP 1218` §7.3 F1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditGeometryReport {
    /// Number of lines modified when wrapping a subtree in `if cond`.
    pub wrap_diff_lines: usize,
    /// Whether a 2-space indentation slip on a trailing sibling after a deep block
    /// still parses cleanly (silent tree reparenting defect) instead of failing loudly.
    pub silent_reparent_on_slip: bool,
    /// Whether the lossless CST round-tripped byte-for-byte.
    pub cst_roundtrip_exact: bool,
}

/// Measure edit geometry for an indentation-based (Option A′) vs. brace-based (Option B)
/// source representation of a screen with a deep scrollable body and a trailing sibling.
pub fn measure_edit_geometry(src: &str, wrapped: &str, slipped: &str) -> EditGeometryReport {
    let before: Vec<&str> = src.lines().collect();
    let after: Vec<&str> = wrapped.lines().collect();
    let unchanged = before.iter().filter(|l| after.contains(l)).count();
    let wrap_diff_lines =
        before.len().saturating_sub(unchanged) + after.len().saturating_sub(unchanged);
    let cst = parse_cst(src);
    let cst_roundtrip_exact = cst.text() == src && cst.is_balanced();
    let silent_reparent_on_slip = crate::parse(slipped).is_ok();
    EditGeometryReport {
        wrap_diff_lines,
        silent_reparent_on_slip,
        cst_roundtrip_exact,
    }
}
