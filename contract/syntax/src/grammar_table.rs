//! Single-source Contract grammar tables (`P11`, `P15`, `LLP 1223.000` D1).
//!
//! Consumed by `lex_raw`, `lexer`, `parser`, `cst`, and `contract_lower::editor_grammar`
//! so keywords, physical units, operators, and pseudo-names never drift.

/// Authoritative Contract Slate v1 structural, declaration, and expression keywords (`LLP 1248`).
///
/// Excludes non-keywords (`null`) and retired keywords (`out`, `shape`, `and`, `or`, `not`).
pub const KEYWORDS: &[&str] = &[
    "action",
    "after",
    "always",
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
    "more",
    "mutation",
    "never",
    "next",
    "none",
    "order",
    "pages",
    "parts",
    "preview",
    "props",
    "provide",
    "query",
    "redirect",
    "resource",
    "retry",
    "routes",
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

// Literal prefixes let the compiler specialize each comparison in the scanner.
macro_rules! operators {
    ($($op:literal),* $(,)?) => {
        /// Compound and single-character punctuation/operators, ordered longest-first.
        pub const OPERATORS: &[&str] = &[$($op),*];

        pub(crate) fn match_operator(rest: &str) -> Option<&'static str> {
            $(if rest.starts_with($op) {
                return Some($op);
            })*
            None
        }
    };
}

operators![
    "===", "!==", "/-", "??", "?.", "::", "==", "!=", "<=", ">=", "&&", "||", "=>", "->", "..",
    "(", ")", "{", "}", "[", "]", ",", ":", ";", "?", ".", "=", "+", "-", "*", "/", "%", "<", ">",
    "!", "&", "|", "@",
];

/// Infix operators that continue an expression across a newline at the end of a line (`LLP 1254.000` D2).
/// Explicitly excludes `:`, `?`, `<`, `>`, and `%` so block headers, option types, generics, and units stay unambiguous.
pub const CONTINUATION_OPERATORS: &[&str] =
    &["||", "&&", "??", "+", "-", "*", "/", "==", "!=", "<=", ">="];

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
pub const PART_PSEUDOS: &[&str] = &[
    "placeholder",
    "selection",
    "backdrop",
    "color-swatch",
    "slider-track",
    "slider-fill",
    "slider-thumb",
];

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
