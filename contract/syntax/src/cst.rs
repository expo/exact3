//! Lossless Green/Red Concrete Syntax Tree (CST) for Contract (`LLP 1172.013` step 16,
//! `LLP 1209.009` D3, `LLP 1216.000` D1/D6).
//!
//! Preserves every byte of input (BOM, indentation, spaces, newlines, `//` comments,
//! exact numeric/string/hex-color spellings, and syntax-error fragments) so
//! `parse_cst(src).text() == src` holds unconditionally for every UTF-8 input.
//!
//! Stable structural addresses (`Component.NoteDetail/view/column[0]/button[0]`,
//! `Shape.Note/field.title`, `Component.NoteDetail/action.save`) allow `exact fmt`,
//! `exact edit`, `exact lsp`, `Forma`, and Exact Studio to address and rewrite
//! subtrees without losing trivia or re-parsing string slices.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Every token and structural node kind in the lossless Contract CST.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxKind {
    // ---- Trivia ----
    /// Leading UTF-8 byte order mark (`\u{feff}`).
    Bom,
    /// Horizontal whitespace (spaces or tabs).
    Whitespace,
    /// Line terminator (`\n` or `\r\n`).
    Newline,
    /// Line comment (`// ...` excluding line terminator).
    LineComment,

    // ---- Lexical tokens ----
    /// Identifier or keyword (including hyphenated attribute/key names).
    Ident,
    /// Numeric literal with exact source spelling preserved.
    Number,
    /// Single-line `"..."` string literal.
    Str,
    /// Multi-line `"""..."""` string literal.
    MultilineStr,
    /// Backtick template literal (single-line or multi-line).
    Template,
    /// Bare hex color literal (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`).
    HexColor,
    /// Punctuation or operator token.
    Punct,
    /// Unrecognized byte sequence preserved verbatim for error recovery.
    Error,

    // ---- Structural nodes ----
    /// Root of one Contract source file.
    SourceFile,
    /// `use ...` import declaration.
    UseDecl,
    /// `shape Name` declaration.
    ShapeDecl,
    /// `enum Name` declaration.
    EnumDecl,
    /// `style Name` declaration.
    StyleDecl,
    /// `fn name(...)` declaration.
    FnDecl,
    /// `api Name` declaration.
    ApiDecl,
    /// `source name(...)` declaration.
    SourceDecl,
    /// `collection Name` declaration.
    CollectionDecl,
    /// `operation name(...)` declaration.
    OperationDecl,
    /// `routes name` declaration.
    RoutesDecl,
    /// `component Name` declaration.
    ComponentDecl,
    /// `test "..."` declaration.
    TestDecl,
    /// `check` / `always` / `after` / `never` property declaration.
    PropertyDecl,
    /// Any other top-level declaration or recovered top-level line.
    OtherDecl,
    /// Named field or variant line inside a `shape`, `enum`, `api`, `routes`, or `style`.
    DeclItem,
    /// Component section or member (`props`, `state`, `derive`, `resource`, `mutation`, `action`, `task`, `view`, ...).
    Section,
    /// View element node (`column(...)`, `button(...)`, `text(...)`, etc.).
    ElementNode,
    /// View component call (`ProductCard(...)`).
    ComponentUseNode,
    /// View or action `if` / `else` node.
    IfNode,
    /// View `for` node.
    ForNode,
    /// Unified `match` node.
    MatchNode,
    /// One `Pattern => ...` arm inside a `match`.
    MatchArm,
    /// Local `let` binding line.
    LetNode,
    /// Explicit `empty` view node.
    EmptyNode,
    /// Generic indented block or statement line.
    Line,
}

impl SyntaxKind {
    /// Whether this kind is non-semantic trivia (whitespace, newline, comment, BOM).
    pub const fn is_trivia(self) -> bool {
        matches!(
            self,
            Self::Bom | Self::Whitespace | Self::Newline | Self::LineComment
        )
    }

    /// Whether this kind is a leaf token rather than a composite node.
    pub const fn is_token(self) -> bool {
        matches!(
            self,
            Self::Bom
                | Self::Whitespace
                | Self::Newline
                | Self::LineComment
                | Self::Ident
                | Self::Number
                | Self::Str
                | Self::MultilineStr
                | Self::Template
                | Self::HexColor
                | Self::Punct
                | Self::Error
        )
    }
}

/// An immutable lossless leaf token storing exact source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreenToken {
    kind: SyntaxKind,
    text: Box<str>,
}

impl GreenToken {
    /// Create a new green leaf token.
    pub fn new(kind: SyntaxKind, text: impl Into<Box<str>>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    /// Token kind.
    pub const fn kind(&self) -> SyntaxKind {
        self.kind
    }

    /// Exact verbatim source text of this token.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Byte length in source.
    pub fn byte_len(&self) -> u32 {
        self.text.len() as u32
    }
}

/// One child of a [`GreenNode`]: either a leaf token or a nested green node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GreenElement {
    /// Leaf token.
    Token(GreenToken),
    /// Nested composite node.
    Node(Arc<GreenNode>),
}

impl GreenElement {
    /// Kind of this element.
    pub fn kind(&self) -> SyntaxKind {
        match self {
            Self::Token(t) => t.kind,
            Self::Node(n) => n.kind,
        }
    }

    /// Byte length in source.
    pub fn byte_len(&self) -> u32 {
        match self {
            Self::Token(t) => t.byte_len(),
            Self::Node(n) => n.byte_len,
        }
    }

    /// Append exact verbatim text into `out`.
    pub fn write_text(&self, out: &mut String) {
        match self {
            Self::Token(t) => out.push_str(&t.text),
            Self::Node(n) => n.write_text(out),
        }
    }
}

/// An immutable structural CST node sharing children via [`Arc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GreenNode {
    kind: SyntaxKind,
    /// Optional stable local label (`NoteDetail`, `save`, `column`, ...).
    label: Option<Box<str>>,
    byte_len: u32,
    children: Box<[GreenElement]>,
}

impl GreenNode {
    /// Construct a green node from its children, computing total byte length.
    pub fn new(kind: SyntaxKind, label: Option<String>, children: Vec<GreenElement>) -> Arc<Self> {
        let byte_len = children.iter().map(GreenElement::byte_len).sum();
        Arc::new(Self {
            kind,
            label: label.map(String::into_boxed_str),
            byte_len,
            children: children.into_boxed_slice(),
        })
    }

    /// Node kind.
    pub const fn kind(&self) -> SyntaxKind {
        self.kind
    }

    /// Optional structural label (declaration name, member name, tag name).
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Total byte length covered by this node and all descendants.
    pub const fn byte_len(&self) -> u32 {
        self.byte_len
    }

    /// Direct children (tokens and nodes) in exact source order.
    pub fn children(&self) -> &[GreenElement] {
        &self.children
    }

    /// Reconstruct exact verbatim source text for this subtree.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.byte_len as usize);
        self.write_text(&mut out);
        out
    }

    /// Append exact verbatim text into `out`.
    pub fn write_text(&self, out: &mut String) {
        for child in &self.children {
            child.write_text(out);
        }
    }
}

/// Byte span `[start, end)` in the original source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextRange {
    /// Inclusive start byte offset.
    pub start: usize,
    /// Exclusive end byte offset.
    pub end: usize,
}

impl TextRange {
    /// Construct a byte range.
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Length in bytes.
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Whether the range is empty.
    pub const fn is_empty(self) -> bool {
        self.start >= self.end
    }
}

/// A positioned Red node pointing into an immutable [`GreenNode`] with its
/// byte range and stable structural address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxNode {
    green: Arc<GreenNode>,
    range: TextRange,
    address: String,
    indent: usize,
}

impl SyntaxNode {
    /// Node kind.
    pub fn kind(&self) -> SyntaxKind {
        self.green.kind
    }

    /// Byte range in the source file.
    pub const fn range(&self) -> TextRange {
        self.range
    }

    /// Stable structural address (e.g. `Component.NoteDetail/view/column[0]/button[0]`).
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Indentation width in spaces of this node's opening line.
    pub const fn indent(&self) -> usize {
        self.indent
    }

    /// Underlying green node.
    pub fn green(&self) -> &Arc<GreenNode> {
        &self.green
    }

    /// Exact source text of this node.
    pub fn text(&self) -> String {
        self.green.text()
    }

    /// Direct child structural nodes with their byte ranges and addresses.
    pub fn child_nodes(&self) -> Vec<SyntaxNode> {
        let mut out = Vec::new();
        let mut offset = self.range.start;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for child in self.green.children() {
            let len = child.byte_len() as usize;
            if let GreenElement::Node(node) = child {
                let seg = child_segment(node, &mut counts);
                let addr = if self.address.is_empty() {
                    seg
                } else {
                    format!("{}/{seg}", self.address)
                };
                let child_indent = leading_indent(node);
                out.push(SyntaxNode {
                    green: Arc::clone(node),
                    range: TextRange::new(offset, offset + len),
                    address: addr,
                    indent: child_indent,
                });
            }
            offset += len;
        }
        out
    }

    /// Non-trivia leaf tokens inside this node in source order.
    pub fn significant_tokens(&self) -> Vec<(SyntaxKind, String)> {
        let mut out = Vec::new();
        collect_significant(&self.green, &mut out);
        out
    }
}

fn collect_significant(node: &GreenNode, out: &mut Vec<(SyntaxKind, String)>) {
    for child in node.children() {
        match child {
            GreenElement::Token(tok) if !tok.kind.is_trivia() => {
                out.push((tok.kind, tok.text.to_string()));
            }
            GreenElement::Token(_) => {}
            GreenElement::Node(inner) => collect_significant(inner, out),
        }
    }
}

fn leading_indent(node: &GreenNode) -> usize {
    fn first_non_newline_ws(node: &GreenNode) -> Option<usize> {
        for child in node.children() {
            match child {
                GreenElement::Token(t) => match t.kind {
                    SyntaxKind::Bom | SyntaxKind::Newline => continue,
                    SyntaxKind::Whitespace => return Some(t.text.len()),
                    _ => return Some(0),
                },
                GreenElement::Node(n) => {
                    if let Some(w) = first_non_newline_ws(n) {
                        return Some(w);
                    }
                }
            }
        }
        None
    }
    first_non_newline_ws(node).unwrap_or(0)
}

fn child_segment(node: &GreenNode, counts: &mut BTreeMap<String, usize>) -> String {
    let base = match (node.kind, node.label()) {
        (SyntaxKind::ComponentDecl, Some(n)) => format!("Component.{n}"),
        (SyntaxKind::ShapeDecl, Some(n)) => format!("Shape.{n}"),
        (SyntaxKind::EnumDecl, Some(n)) => format!("Enum.{n}"),
        (SyntaxKind::StyleDecl, Some(n)) => format!("Style.{n}"),
        (SyntaxKind::FnDecl, Some(n)) => format!("Fn.{n}"),
        (SyntaxKind::ApiDecl, Some(n)) => format!("Api.{n}"),
        (SyntaxKind::SourceDecl, Some(n)) => format!("Source.{n}"),
        (SyntaxKind::CollectionDecl, Some(n)) => format!("Collection.{n}"),
        (SyntaxKind::OperationDecl, Some(n)) => format!("Operation.{n}"),
        (SyntaxKind::RoutesDecl, Some(n)) => format!("Routes.{n}"),
        (SyntaxKind::TestDecl, Some(n)) => format!("Test.{n}"),
        (SyntaxKind::PropertyDecl, Some(n)) => format!("Check.{n}"),
        (SyntaxKind::UseDecl, _) => "Use".into(),
        (SyntaxKind::Section, Some(n)) => n.to_string(),
        (SyntaxKind::DeclItem, Some(n)) => n.to_string(),
        (SyntaxKind::ElementNode, Some(tag)) => {
            let idx = *counts
                .entry(tag.to_string())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("{tag}[{idx}]");
        }
        (SyntaxKind::ComponentUseNode, Some(name)) => {
            let idx = *counts
                .entry(name.to_string())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("{name}[{idx}]");
        }
        (SyntaxKind::IfNode, _) => {
            let idx = *counts
                .entry("if".into())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("if[{idx}]");
        }
        (SyntaxKind::ForNode, _) => {
            let idx = *counts
                .entry("for".into())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("for[{idx}]");
        }
        (SyntaxKind::MatchNode, _) => {
            let idx = *counts
                .entry("match".into())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("match[{idx}]");
        }
        (SyntaxKind::MatchArm, _) => {
            let idx = *counts
                .entry("arm".into())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("arm[{idx}]");
        }
        (SyntaxKind::LetNode, Some(name)) => format!("let.{name}"),
        (SyntaxKind::EmptyNode, _) => {
            let idx = *counts
                .entry("empty".into())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            return format!("empty[{idx}]");
        }
        (_, Some(lbl)) => lbl.to_string(),
        (kind, None) => format!("{kind:?}"),
    };
    let count = counts
        .entry(base.clone())
        .and_modify(|c| *c += 1)
        .or_insert(0);
    if *count == 0 {
        base
    } else {
        format!("{base}[{count}]")
    }
}

/// Error returned by CST-addressed structural edit operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstEditError {
    /// Stable error id.
    pub id: &'static str,
    /// Human-readable message.
    pub message: String,
}

impl fmt::Display for CstEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.id, self.message)
    }
}

/// A parsed lossless CST of one Contract source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstFile {
    root: Arc<GreenNode>,
    source: String,
}

impl CstFile {
    /// Root red node covering the entire file.
    pub fn root(&self) -> SyntaxNode {
        SyntaxNode {
            green: Arc::clone(&self.root),
            range: TextRange::new(0, self.root.byte_len as usize),
            address: String::new(),
            indent: 0,
        }
    }

    /// Exact verbatim source text reconstructed from every green leaf.
    pub fn text(&self) -> String {
        self.root.text()
    }

    /// Original source slice.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// All addressable structural nodes in pre-order traversal.
    pub fn all_nodes(&self) -> Vec<SyntaxNode> {
        let mut out = Vec::new();
        fn visit(node: SyntaxNode, out: &mut Vec<SyntaxNode>) {
            let children = node.child_nodes();
            if !node.address.is_empty() {
                out.push(node);
            }
            for child in children {
                visit(child, out);
            }
        }
        visit(self.root(), &mut out);
        out
    }

    /// Every structural address in pre-order.
    pub fn addresses(&self) -> Vec<String> {
        self.all_nodes().into_iter().map(|n| n.address).collect()
    }

    /// Look up one node by its exact structural address.
    pub fn find_by_address(&self, addr: &str) -> Option<SyntaxNode> {
        if addr.is_empty() {
            return Some(self.root());
        }
        self.all_nodes().into_iter().find(|n| n.address == addr)
    }

    /// Compare non-trivia tokens (kinds and exact verbatim spellings) with another CST.
    pub fn significant_tokens_eq(&self, other: &Self) -> bool {
        self.root().significant_tokens() == other.root().significant_tokens()
    }

    /// Replace the node at `addr` with `replacement` (auto-reindenting `replacement`
    /// to match the target node's indentation when `replacement` starts unindented).
    pub fn replace_at(&self, addr: &str, replacement: &str) -> Result<String, CstEditError> {
        let target = self.find_by_address(addr).ok_or_else(|| CstEditError {
            id: "cst-address-not-found",
            message: format!("no CST node at address `{addr}`"),
        })?;
        let reindented =
            reindent_snippet(replacement, target.indent, target.text().ends_with('\n'));
        let mut out = self.source.clone();
        out.replace_range(target.range.start..target.range.end, &reindented);
        Ok(out)
    }

    /// Delete the node at `addr`, preserving surrounding comments and blank lines.
    pub fn delete_at(&self, addr: &str) -> Result<String, CstEditError> {
        let target = self.find_by_address(addr).ok_or_else(|| CstEditError {
            id: "cst-address-not-found",
            message: format!("no CST node at address `{addr}`"),
        })?;
        let mut out = self.source.clone();
        out.replace_range(target.range.start..target.range.end, "");
        Ok(out)
    }

    /// Insert `snippet` as the `index`-th child under `parent_addr` (indented one level
    /// deeper than `parent_addr`, or matching existing children).
    pub fn insert_child_at(
        &self,
        parent_addr: &str,
        index: usize,
        snippet: &str,
    ) -> Result<String, CstEditError> {
        let parent = self
            .find_by_address(parent_addr)
            .ok_or_else(|| CstEditError {
                id: "cst-address-not-found",
                message: format!("no CST node at address `{parent_addr}`"),
            })?;
        let children = parent.child_nodes();
        let child_indent = children.first().map(|c| c.indent).unwrap_or_else(|| {
            if parent_addr.is_empty() {
                0
            } else {
                parent.indent + 2
            }
        });
        let insert_at = if index < children.len() {
            children[index].range.start
        } else {
            parent.range.end
        };
        let needs_leading_nl = insert_at > 0
            && !self
                .source
                .as_bytes()
                .get(insert_at - 1)
                .is_some_and(|&b| b == b'\n');
        let mut formatted = String::new();
        if needs_leading_nl {
            formatted.push('\n');
        }
        formatted.push_str(&reindent_snippet(snippet, child_indent, true));
        let mut out = self.source.clone();
        out.insert_str(insert_at, &formatted);
        Ok(out)
    }

    /// Move the subtree at `from_addr` into `to_parent_addr` at child position `index`,
    /// preserving comments and internal relative indentation.
    pub fn move_node(
        &self,
        from_addr: &str,
        to_parent_addr: &str,
        index: usize,
    ) -> Result<String, CstEditError> {
        let src_node = self
            .find_by_address(from_addr)
            .ok_or_else(|| CstEditError {
                id: "cst-address-not-found",
                message: format!("no CST node at address `{from_addr}`"),
            })?;
        if to_parent_addr == from_addr || to_parent_addr.starts_with(&format!("{from_addr}/")) {
            return Err(CstEditError {
                id: "cst-move-into-self",
                message: format!("cannot move `{from_addr}` inside itself (`{to_parent_addr}`)"),
            });
        }
        let snippet = dedent_snippet(&src_node.text(), src_node.indent);
        let removed = self.delete_at(from_addr)?;
        let reparsed = parse_cst(&removed);
        reparsed.insert_child_at(to_parent_addr, index, &snippet)
    }
}

fn dedent_snippet(text: &str, base_indent: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for chunk in text.split_inclusive('\n') {
        let stripped = strip_spaces(chunk, base_indent);
        out.push_str(stripped);
    }
    out
}

fn strip_spaces(line: &str, max: usize) -> &str {
    let mut count = 0;
    for b in line.bytes() {
        if b == b' ' && count < max {
            count += 1;
        } else {
            break;
        }
    }
    &line[count..]
}

fn reindent_snippet(snippet: &str, target_indent: usize, ensure_trailing_newline: bool) -> String {
    let min_indent = snippet
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let prefix = " ".repeat(target_indent);
    let mut out = String::with_capacity(snippet.len() + target_indent * 4);
    for chunk in snippet.split_inclusive('\n') {
        let has_nl = chunk.ends_with('\n');
        let body = chunk.strip_suffix('\n').unwrap_or(chunk);
        let body_cr = body.strip_suffix('\r');
        let core = body_cr.unwrap_or(body);
        if !core.trim().is_empty() {
            out.push_str(&prefix);
            out.push_str(strip_spaces(core, min_indent));
        }
        if body_cr.is_some() {
            out.push('\r');
        }
        if has_nl {
            out.push('\n');
        }
    }
    if ensure_trailing_newline && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

// ---- Lossless scanner & hierarchical builder --------------------------------

const CST_PUNCT: &[&str] = &[
    "==", "!=", "<=", ">=", "&&", "||", "=>", "->", "??", "?.", "::", "(", ")", "{", "}", "[", "]",
    ",", ":", "?", ".", "=", "+", "-", "*", "/", "%", "<", ">", "!", "&", "|",
];

#[derive(Debug, Clone)]
struct RawLine {
    /// Leading space count (significant when `has_code` is true).
    indent: usize,
    /// Whether this line has any non-trivia tokens.
    has_code: bool,
    /// First significant token text (when `has_code` is true).
    head: Option<String>,
    /// Second significant token text (when present).
    second: Option<String>,
    /// Third significant token text (when present).
    third: Option<String>,
    /// Bracket nesting depth at the start of this line.
    start_depth: usize,
    /// Exact tokens comprising this physical line (including trailing newline if any).
    tokens: Vec<GreenToken>,
}

/// Parse `src` into a lossless green/red [`CstFile`]. Never fails and preserves
/// every byte verbatim.
pub fn parse_cst(src: &str) -> CstFile {
    let raw_lines = lex_lossless_lines(src);
    let root = build_file_node(&raw_lines);
    CstFile {
        root,
        source: src.to_string(),
    }
}

fn lex_lossless_lines(src: &str) -> Vec<RawLine> {
    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let mut lines = Vec::new();
    let mut bracket_depth = 0usize;

    while pos < bytes.len() {
        let start_depth = bracket_depth;
        let mut tokens = Vec::new();
        let mut indent = 0usize;
        let mut at_line_start = true;
        let mut first_code_seen = false;
        let mut head = None;
        let mut second = None;
        let mut third = None;

        if pos == 0 && src.starts_with('\u{feff}') {
            tokens.push(GreenToken::new(SyntaxKind::Bom, "\u{feff}"));
            pos += '\u{feff}'.len_utf8();
        }

        while pos < bytes.len() {
            let b = bytes[pos];
            if b == b'\r' || b == b'\n' {
                let nl_start = pos;
                if b == b'\r' && bytes.get(pos + 1) == Some(&b'\n') {
                    pos += 2;
                } else {
                    pos += 1;
                }
                tokens.push(GreenToken::new(SyntaxKind::Newline, &src[nl_start..pos]));
                break;
            }
            if b == b' ' || b == b'\t' {
                let ws_start = pos;
                while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                    pos += 1;
                }
                let ws = &src[ws_start..pos];
                if at_line_start {
                    indent = ws.len();
                }
                tokens.push(GreenToken::new(SyntaxKind::Whitespace, ws));
                continue;
            }
            at_line_start = false;
            if src[pos..].starts_with("//") {
                let c_start = pos;
                while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                    pos += 1;
                }
                tokens.push(GreenToken::new(SyntaxKind::LineComment, &src[c_start..pos]));
                continue;
            }
            // Triple-quoted multiline string `"""..."""`.
            if src[pos..].starts_with("\"\"\"") {
                let s_start = pos;
                pos += 3;
                while pos < bytes.len() {
                    if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                        pos += 1 + char_len(src, pos + 1);
                    } else if src[pos..].starts_with("\"\"\"") {
                        pos += 3;
                        break;
                    } else {
                        pos += char_len(src, pos);
                    }
                }
                let tok = GreenToken::new(SyntaxKind::MultilineStr, &src[s_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Single-line double-quoted string `"..."`.
            if b == b'"' {
                let s_start = pos;
                pos += 1;
                while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                    if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                        let next_b = bytes[pos + 1];
                        if next_b == b'\r' || next_b == b'\n' {
                            pos += 1;
                            break;
                        }
                        pos += 1 + char_len(src, pos + 1);
                    } else if bytes[pos] == b'"' {
                        pos += 1;
                        break;
                    } else {
                        pos += char_len(src, pos);
                    }
                }
                let tok = GreenToken::new(SyntaxKind::Str, &src[s_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Backtick template literal (may span lines).
            if b == b'`' {
                let t_start = pos;
                let end = crate::lexer::template_literal_end(src, pos)
                    .map(|e| e + 1)
                    .unwrap_or(bytes.len());
                pos = end;
                let tok = GreenToken::new(SyntaxKind::Template, &src[t_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Hex color literal `#RGB` / `#RGBA` / `#RRGGBB` / `#RRGGBBAA`.
            if b == b'#' {
                let h_start = pos;
                pos += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_hexdigit() {
                    pos += 1;
                }
                let digits = pos - h_start - 1;
                let kind = if matches!(digits, 3 | 4 | 6 | 8) {
                    SyntaxKind::HexColor
                } else {
                    SyntaxKind::Error
                };
                let tok = GreenToken::new(kind, &src[h_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Number literal.
            if b.is_ascii_digit() {
                let n_start = pos;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                if bytes.get(pos) == Some(&b'.')
                    && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)
                {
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
                let tok = GreenToken::new(SyntaxKind::Number, &src[n_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Vendor-prefixed CSS/Exact attribute names (`-webkit-`, `-apple-`, `-exact-`, `--exact-`).
            if b == b'-'
                && ["-webkit-", "-apple-", "-exact-", "--exact-"]
                    .iter()
                    .any(|p| src[pos..].starts_with(*p))
            {
                let i_start = pos;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'-' | b'_'))
                {
                    pos += 1;
                }
                let tok = GreenToken::new(SyntaxKind::Ident, &src[i_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Identifier or hyphenated attribute/key name.
            if b.is_ascii_alphabetic() || b == b'_' {
                let i_start = pos;
                pos += 1;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric()
                        || bytes[pos] == b'_'
                        || (bytes[pos] == b'-'
                            && bytes.get(pos + 1).is_some_and(u8::is_ascii_alphabetic)))
                {
                    pos += 1;
                }
                let tok = GreenToken::new(SyntaxKind::Ident, &src[i_start..pos]);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                continue;
            }
            // Punctuation / operators.
            if let Some(&p) = CST_PUNCT.iter().find(|&&p| src[pos..].starts_with(p)) {
                match p {
                    "(" | "[" | "{" => bracket_depth += 1,
                    ")" | "]" | "}" => bracket_depth = bracket_depth.saturating_sub(1),
                    _ => {}
                }
                let tok = GreenToken::new(SyntaxKind::Punct, p);
                record_sig(
                    &tok,
                    &mut first_code_seen,
                    &mut head,
                    &mut second,
                    &mut third,
                );
                tokens.push(tok);
                pos += p.len();
                continue;
            }
            // Error recovery: keep any unrecognized character verbatim.
            let len = char_len(src, pos);
            let tok = GreenToken::new(SyntaxKind::Error, &src[pos..pos + len]);
            record_sig(
                &tok,
                &mut first_code_seen,
                &mut head,
                &mut second,
                &mut third,
            );
            tokens.push(tok);
            pos += len;
        }

        lines.push(RawLine {
            indent,
            has_code: first_code_seen,
            head,
            second,
            third,
            start_depth,
            tokens,
        });
    }

    lines
}

fn record_sig(
    tok: &GreenToken,
    seen: &mut bool,
    head: &mut Option<String>,
    second: &mut Option<String>,
    third: &mut Option<String>,
) {
    *seen = true;
    if head.is_none() {
        *head = Some(tok.text.to_string());
    } else if second.is_none() {
        *second = Some(tok.text.to_string());
    } else if third.is_none() {
        *third = Some(tok.text.to_string());
    }
}

fn char_len(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map(char::len_utf8).unwrap_or(1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    TopLevel,
    ComponentBody,
    ViewBody,
    DeclBody,
    MatchBody,
    GenericBody,
}

fn build_file_node(lines: &[RawLine]) -> Arc<GreenNode> {
    let mut cursor = 0usize;
    let children = build_block(lines, &mut cursor, 0, Context::TopLevel);
    GreenNode::new(SyntaxKind::SourceFile, None, children)
}

fn build_block(
    lines: &[RawLine],
    cursor: &mut usize,
    min_indent: usize,
    ctx: Context,
) -> Vec<GreenElement> {
    let mut out = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if !line.has_code {
            // Trivia-only lines stay attached at the current level unless a following
            // code line dedents out of this block (except at top-level where we own all).
            if ctx != Context::TopLevel
                && next_code_indent(lines, *cursor).is_some_and(|i| i < min_indent)
            {
                break;
            }
            for tok in &line.tokens {
                out.push(GreenElement::Token(tok.clone()));
            }
            *cursor += 1;
            continue;
        }
        if ctx != Context::TopLevel && line.start_depth == 0 && line.indent < min_indent {
            break;
        }
        let node = build_item(lines, cursor, ctx);
        out.push(GreenElement::Node(node));
    }
    out
}

fn next_code_indent(lines: &[RawLine], from: usize) -> Option<usize> {
    lines[from..].iter().find(|l| l.has_code).map(|l| {
        if l.start_depth > 0 {
            usize::MAX
        } else {
            l.indent
        }
    })
}

fn build_item(lines: &[RawLine], cursor: &mut usize, ctx: Context) -> Arc<GreenNode> {
    let start_line = &lines[*cursor];
    let base_indent = start_line.indent;
    let (kind, label, child_ctx) = classify_line(start_line, ctx);

    let mut children: Vec<GreenElement> = start_line
        .tokens
        .iter()
        .cloned()
        .map(GreenElement::Token)
        .collect();
    *cursor += 1;

    // Absorb continuation lines inside open brackets (`()`, `[]`, `{}`).
    while *cursor < lines.len() && lines[*cursor].start_depth > 0 {
        for tok in &lines[*cursor].tokens {
            children.push(GreenElement::Token(tok.clone()));
        }
        *cursor += 1;
    }

    // Absorb indented children belonging strictly deeper than `base_indent`.
    if let Some(next_indent) = next_code_indent(lines, *cursor) {
        if next_indent > base_indent {
            let nested = build_block(lines, cursor, next_indent, child_ctx);
            children.extend(nested);
        }
    }

    GreenNode::new(kind, label, children)
}

fn classify_line(line: &RawLine, ctx: Context) -> (SyntaxKind, Option<String>, Context) {
    let h = line.head.as_deref().unwrap_or("");
    let s = line.second.as_deref();
    let t = line.third.as_deref();
    match ctx {
        Context::TopLevel => match h {
            "use" => (SyntaxKind::UseDecl, None, Context::DeclBody),
            "shape" => (
                SyntaxKind::ShapeDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "enum" => (
                SyntaxKind::EnumDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "style" => (
                SyntaxKind::StyleDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "fn" => (
                SyntaxKind::FnDecl,
                s.map(str::to_string),
                Context::GenericBody,
            ),
            "api" => (
                SyntaxKind::ApiDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "source" => (
                SyntaxKind::SourceDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "collection" => (
                SyntaxKind::CollectionDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "operation" => (
                SyntaxKind::OperationDecl,
                s.map(str::to_string),
                Context::GenericBody,
            ),
            "routes" => (
                SyntaxKind::RoutesDecl,
                s.map(str::to_string),
                Context::DeclBody,
            ),
            "app" | "component" | "members" => (
                SyntaxKind::ComponentDecl,
                s.map(str::to_string),
                Context::ComponentBody,
            ),
            "test" => (
                SyntaxKind::TestDecl,
                s.map(|raw| raw.trim_matches('"').to_string()),
                Context::GenericBody,
            ),
            "check" | "always" | "after" | "never" => (
                SyntaxKind::PropertyDecl,
                s.map(|raw| raw.trim_matches('"').to_string()),
                Context::GenericBody,
            ),
            _ => (
                SyntaxKind::OtherDecl,
                Some(h.to_string()),
                Context::GenericBody,
            ),
        },
        Context::ComponentBody => match h {
            "view" => (SyntaxKind::Section, Some("view".into()), Context::ViewBody),
            "props" | "inject" | "provide" | "slot" | "params" | "parts" => {
                (SyntaxKind::Section, Some(h.to_string()), Context::DeclBody)
            }
            "state" | "derive" | "resource" | "mutation" | "action" | "task" | "tool"
            | "sequence" | "budget" => {
                let lbl = match s {
                    Some(name)
                        if name
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_') =>
                    {
                        format!("{h}.{name}")
                    }
                    _ => h.to_string(),
                };
                (SyntaxKind::Section, Some(lbl), Context::GenericBody)
            }
            _ => (
                SyntaxKind::Section,
                Some(h.to_string()),
                Context::GenericBody,
            ),
        },
        Context::ViewBody => match h {
            "if" | "else" => (SyntaxKind::IfNode, None, Context::ViewBody),
            "for" => (SyntaxKind::ForNode, None, Context::ViewBody),
            "match" => (SyntaxKind::MatchNode, None, Context::MatchBody),
            "let" => (
                SyntaxKind::LetNode,
                s.map(str::to_string),
                Context::ViewBody,
            ),
            "empty" if s.is_none() => (SyntaxKind::EmptyNode, None, Context::ViewBody),
            _ if h.chars().next().is_some_and(char::is_uppercase) => (
                SyntaxKind::ComponentUseNode,
                Some(h.to_string()),
                Context::ViewBody,
            ),
            _ => (
                SyntaxKind::ElementNode,
                Some(h.to_string()),
                Context::ViewBody,
            ),
        },
        Context::MatchBody => (SyntaxKind::MatchArm, None, Context::ViewBody),
        Context::DeclBody => {
            let lbl = match (h, s, t) {
                ("source", Some(name), _) => Some(format!("source.{name}")),
                (field, Some(":"), _) => Some(format!("field.{field}")),
                _ => Some(h.to_string()),
            };
            (SyntaxKind::DeclItem, lbl, Context::DeclBody)
        }
        Context::GenericBody => match h {
            "if" | "else" => (SyntaxKind::IfNode, None, Context::GenericBody),
            "match" => (SyntaxKind::MatchNode, None, Context::MatchBody),
            "let" => (
                SyntaxKind::LetNode,
                s.map(str::to_string),
                Context::GenericBody,
            ),
            _ => (SyntaxKind::Line, None, Context::GenericBody),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const SAMPLE: &str = "\
// Header comment
shape Note
  id: number
  title: string

component NoteDetail(id: number)
  // State comment
  state draft: string? = none
  action save
    draft = none
  view
    // Main stack
    column(gap=8, padding=16)
      // Title field
      input(value=title, aria-label=\"Title\", testId=\"title\")
      button(\"Save\", press=save, testId=\"save\")
      text(\"1.00\", color=#fff)
";

    #[test]
    fn lossless_round_trip_preserves_every_byte_and_comment() {
        let cst = parse_cst(SAMPLE);
        assert_eq!(cst.text(), SAMPLE);
        let root = cst.root();
        assert_eq!(root.kind(), SyntaxKind::SourceFile);
        assert_eq!(root.range(), TextRange::new(0, SAMPLE.len()));
    }

    #[test]
    fn stable_addresses_locate_and_edit_nodes_without_dropping_trivia() {
        let cst = parse_cst(SAMPLE);
        assert!(cst.find_by_address("Shape.Note/field.title").is_some());
        assert!(cst
            .find_by_address("Component.NoteDetail/action.save")
            .is_some());
        assert!(cst
            .find_by_address("Component.NoteDetail/view/column[0]/button[0]")
            .is_some());

        let replaced = cst
            .replace_at(
                "Component.NoteDetail/view/column[0]/button[0]",
                "button(\"Update\", press=save, testId=\"save\")",
            )
            .expect("replace succeeds");
        assert!(replaced.contains("// Header comment"));
        assert!(replaced.contains("// Title field"));
        assert!(replaced.contains("      button(\"Update\", press=save, testId=\"save\")\n"));
        assert_eq!(parse_cst(&replaced).text(), replaced);

        let inserted = cst
            .insert_child_at(
                "Component.NoteDetail/view/column[0]",
                1,
                "text(\"Inserted\", testId=\"ins\")",
            )
            .expect("insert succeeds");
        assert!(inserted.contains("      text(\"Inserted\", testId=\"ins\")\n"));
        assert_eq!(parse_cst(&inserted).text(), inserted);
    }

    #[test]
    fn move_node_relocates_subtree_with_comments_intact() {
        let src = "\
component App
  view
    column(gap=8)
      row(gap=4)
        text(\"Moved\")
      row(gap=4)
        text(\"Stay\")
";
        let cst = parse_cst(src);
        let moved = cst
            .move_node(
                "Component.App/view/column[0]/row[0]/text[0]",
                "Component.App/view/column[0]/row[1]",
                0,
            )
            .expect("move succeeds");
        assert_eq!(parse_cst(&moved).text(), moved);
        let after = parse_cst(&moved);
        let first_in_row1 = after
            .find_by_address("Component.App/view/column[0]/row[1]/text[0]")
            .expect("moved text at row[1]/text[0]");
        assert!(first_in_row1.text().contains("\"Moved\""));
    }

    #[test]
    fn multiline_strings_and_templates_round_trip_losslessly() {
        let src = "\
component Doc
  derive body = \"\"\"
    line one
    line two
  \"\"\"
  derive tpl = `hello
    ${name}`
  view
    text(body)
";
        let cst = parse_cst(src);
        assert_eq!(cst.text(), src);
    }

    #[test]
    fn error_recovery_preserves_unrecognized_bytes() {
        let broken = "component Bad\n  view\n    text(@#$% \"unterminated\n";
        let cst = parse_cst(broken);
        assert_eq!(cst.text(), broken);
    }

    // ---- W1 seeded failure tests (LLP 1177.010) ----

    #[derive(Clone, Copy)]
    enum SeededFault {
        None,
        DropComment,
        AlterLiteral,
        ShiftAddress,
    }

    fn verify_invariants(src: &str, fault: SeededFault) -> Result<(), String> {
        let cst = parse_cst(src);
        let mut rendered = cst.text();
        match fault {
            SeededFault::None => {}
            SeededFault::DropComment => {
                rendered = rendered.replace("// Title field", "");
            }
            SeededFault::AlterLiteral => {
                rendered = rendered.replace("\"1.00\"", "\"1\"");
            }
            SeededFault::ShiftAddress => {
                let shifted = "Component.NoteDetail/view/column[0]/button[1]";
                if cst.find_by_address(shifted).is_none() {
                    return Err(format!("shifted address `{shifted}` missed"));
                }
            }
        }
        if rendered != src {
            return Err("lossless CST round-trip diverged from source".into());
        }
        if cst
            .find_by_address("Component.NoteDetail/view/column[0]/button[0]")
            .is_none()
        {
            return Err("expected button[0] address missing".into());
        }
        Ok(())
    }

    #[test]
    fn w1_seeded_cst_faults_are_refused() {
        assert!(verify_invariants(SAMPLE, SeededFault::None).is_ok());
        assert!(verify_invariants(SAMPLE, SeededFault::DropComment).is_err());
        assert!(verify_invariants(SAMPLE, SeededFault::AlterLiteral).is_err());
        assert!(verify_invariants(SAMPLE, SeededFault::ShiftAddress).is_err());
    }

    #[test]
    fn apps_corpus_round_trips_byte_exact_and_fast() {
        let apps_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
        let mut files = Vec::new();
        fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("contract") {
                    out.push(path);
                }
            }
        }
        collect(&apps_dir, &mut files);
        assert!(
            !files.is_empty(),
            "expected tracked .contract files in apps/"
        );
        for path in &files {
            let src = std::fs::read_to_string(path).expect("read contract file");
            let started = std::time::Instant::now();
            let cst = parse_cst(&src);
            let elapsed = started.elapsed();
            assert_eq!(
                cst.text(),
                src,
                "lossless round-trip failed on {}",
                path.display()
            );
            assert!(
                elapsed.as_millis() < 200,
                "CST parse of {} took {:?}",
                path.display(),
                elapsed
            );
        }
    }
}
