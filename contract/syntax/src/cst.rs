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
    /// Brace-delimited declaration, view, action, or style block `{ ... }`.
    BraceBlock,
    /// Indentation-delimited declaration, view, action, or style block.
    IndentBlock,
    /// Parenthesized argument or expression list `(...)`.
    ParenGroup,
    /// Bracketed list or style array `[...]`.
    BracketGroup,
    /// Brace-delimited child, control, style, or import group `{...}`.
    BraceGroup,
    /// A single logical line / item inside a block.
    Line,
    /// A slashdash-disabled item (`/- <item>`).
    SlashdashItem,
    /// `component ...` declaration.
    ComponentDecl,
    /// `style ...` declaration.
    StyleDecl,
    /// `api ...` declaration.
    ApiDecl,
    /// `assert ...` declaration.
    AssertDecl,
    /// `assert Comp(...) { ... }` scenario declaration.
    AssertScenario,
    /// `preview ...` declaration.
    PreviewDecl,
    /// `app ... uses [...]` declaration.
    AppDecl,
    /// `data name: T from "./path"` build-time static data declaration (`LLP 1234`).
    DataDecl,
    /// `fragment ...` declaration.
    FragmentDecl,
    /// `query ...` declaration.
    QueryDecl,
    /// `chrome ...` block.
    ChromeBlock,
    /// View element node (`tag(...) { ... }`).
    ElementNode,
    /// Parenthesized element argument list `(...)`.
    ParenArgs,
    /// Named attribute `k=v`.
    Attr,
    /// Style property row.
    StyleRow,
    /// `:hover` / `&:hover` pseudo-state block.
    StateBlock,
    /// `::placeholder` pseudo-element block.
    PartBlock,
    /// `@media (...)` block.
    MediaBlock,
    /// Postfix optional type `T?`.
    OptionalType,
    /// Generic type arguments `<...>`.
    GenericArgs,
    /// Physical unit literal (`14px`, `300ms`, `100%`).
    UnitLiteral,
    /// Ternary conditional expression `a ? b : c`.
    TernaryExpr,
    /// Typed hole expression or node `?`.
    HoleExpr,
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
                SyntaxKind::ParenGroup | SyntaxKind::ParenArgs => {
                    matches!(node.children.first(), Some(CstChild::Token(t)) if t.text == "(")
                        && matches!(node.children.last(), Some(CstChild::Token(t)) if t.text == ")")
                }
                SyntaxKind::BracketGroup => {
                    matches!(node.children.first(), Some(CstChild::Token(t)) if t.text == "[")
                        && matches!(node.children.last(), Some(CstChild::Token(t)) if t.text == "]")
                }
                SyntaxKind::BraceGroup | SyntaxKind::BraceBlock => {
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

/// Tokenize `src` into a byte-exact stream of lossless [`CstToken`]s using the single
/// shared [`crate::lex_raw::scan_raw`] scanner (`LLP 1223.000` D1, `P11`).
pub fn lex_cst(src: &str) -> Vec<CstToken> {
    use crate::lex_raw::{scan_raw, RawKind};
    scan_raw(src)
        .into_iter()
        .map(|rt| {
            let kind = match rt.kind {
                RawKind::Bom | RawKind::Whitespace => SyntaxKind::Whitespace,
                RawKind::Newline => SyntaxKind::Newline,
                RawKind::Comment => SyntaxKind::Comment,
                RawKind::Slashdash => SyntaxKind::Slashdash,
                RawKind::Ident => SyntaxKind::Ident,
                RawKind::Number => SyntaxKind::Number,
                RawKind::UnitNumber => SyntaxKind::UnitLiteral,
                RawKind::Str => SyntaxKind::Str,
                RawKind::Template => SyntaxKind::Template,
                RawKind::HexColor => SyntaxKind::HexColor,
                RawKind::Punct => SyntaxKind::Punct,
                RawKind::Error => SyntaxKind::Error,
            };
            CstToken {
                kind,
                text: rt.text(src).to_string(),
                start: rt.start as usize,
                end: rt.end as usize,
                line: rt.line,
                col: rt.col,
            }
        })
        .collect()
}

/// Physical units admitted by Contract vNext (`LLP 1223.000` D1).
pub fn is_known_unit(unit: &str) -> bool {
    crate::grammar_table::is_known_unit(unit)
}

/// Parse `src` into a grammar-aware, byte-exact lossless [`CstNode`] driven by the
/// single shared lexer and parser (`LLP 1223.000` D4, `parse_cst(src).text() == src`).
pub fn parse_cst(src: &str) -> CstNode {
    let (raw, events) = crate::parser::parse_cst_events(src);
    crate::cst_build::build_cst(src, &raw, events)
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
