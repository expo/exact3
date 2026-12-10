//! Single-source Contract grammar tables (`P11`, `P15`, `LLP 1223.000` D1).
//!
//! Consumed by `lex_raw`, `lexer`, `parser`, `cst`, and `contract_lower::editor_grammar`
//! so keywords, physical units, operators, and pseudo-names never drift.

/// Authoritative Contract structural, declaration, and expression keywords.
///
/// Excludes non-keywords (`null`) and retired keywords (`out`, `LLP 1223.001` D5).
pub const KEYWORDS: &[&str] = &[
    "action",
    "after",
    "always",
    "and",
    "api",
    "app",
    "as",
    "assert",
    "atom",
    "by",
    "case",
    "chrome",
    "collection",
    "component",
    "data",
    "decoration",
    "derive",
    "do",
    "elif",
    "else",
    "empty",
    "enum",
    "event",
    "expect",
    "false",
    "fn",
    "font",
    "for",
    "fragment",
    "from",
    "if",
    "in",
    "inject",
    "is",
    "key",
    "keyframes",
    "let",
    "limit",
    "match",
    "mutation",
    "never",
    "none",
    "not",
    "or",
    "order",
    "parts",
    "preview",
    "props",
    "provide",
    "query",
    "redirect",
    "resource",
    "routes",
    "shape",
    "slot",
    "some",
    "source",
    "state",
    "style",
    "task",
    "test",
    "theme",
    "true",
    "type",
    "use",
    "uses",
    "view",
    "when",
    "where",
    "with",
];

/// Top-level declaration starter keywords (column-0 recovery table).
pub const TOP_LEVEL_KEYWORDS: &[&str] = &[
    "after",
    "always",
    "api",
    "app",
    "assert",
    "atom",
    "collection",
    "component",
    "data",
    "decoration",
    "enum",
    "fn",
    "font",
    "keyframes",
    "never",
    "preview",
    "routes",
    "shape",
    "source",
    "style",
    "test",
    "theme",
    "type",
    "use",
];

/// Physical unit suffixes lexed atomically when directly touching a number (`14px`, `300ms`).
///
/// `%` stays a separate punctuation token so `50 % 3` vs. `50%` remains contextually exact.
pub const KNOWN_UNITS: &[&str] = &[
    "px", "ms", "s", "deg", "rem", "em", "vh", "vw", "dvh", "dvw", "fr", "ch",
];

/// Compound and single-character punctuation/operators, ordered longest-first.
pub const OPERATORS: &[&str] = &[
    "===", "!==", "/-", "??", "?.", "::", "==", "!=", "<=", ">=", "&&", "||", "=>", "->", "..",
    "(", ")", "{", "}", "[", "]", ",", ":", ";", "?", ".", "=", "+", "-", "*", "/", "%", "<", ">",
    "!", "&", "|", "@",
];

/// Interactive pseudo-state names admitted in `style` and element blocks.
pub const STATE_PSEUDOS: &[&str] = &[
    "hover",
    "active",
    "focus",
    "focus-visible",
    "disabled",
    "checked",
];

/// Pseudo-element part names admitted in `style` and element blocks.
pub const PART_PSEUDOS: &[&str] = &["placeholder"];

/// Whether `word` is an admitted physical unit suffix (excluding `%`).
pub fn is_known_unit(word: &str) -> bool {
    KNOWN_UNITS.contains(&word)
}

/// Canonical `&'static str` slice for a known unit suffix, if admitted.
pub fn known_unit_static(word: &str) -> Option<&'static str> {
    KNOWN_UNITS.iter().copied().find(|&u| u == word)
}

/// Whether `word` begins a top-level declaration at column 0.
pub fn is_top_level_keyword(word: &str) -> bool {
    TOP_LEVEL_KEYWORDS.contains(&word)
}
