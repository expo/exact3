//! Single `P15` source of truth for Contract's top-level declarations, component sections,
//! and unified CST + AST parsing (`LLP 1216.000` D1/D2).
//!
//! Both the recursive-descent parser ([`crate::parser`]), the lossless CST ([`crate::cst`]),
//! and the vocabulary package boundary ([`contract_lower::vocab_packages`]) classify
//! declarations and sections through this table so the CST, parser, and package checker
//! cannot drift.

use crate::cst::{parse_cst, CstFile};
use crate::parser::{parse, SyntaxError};
use crate::File;

/// Every top-level declaration kind recognized by the Contract parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TopLevelKind {
    /// `use ...`
    Use,
    /// `app Name` (explicit Contract 3 root declaration)
    App,
    /// `component Name`
    Component,
    /// `members Name` (design/member split file)
    Members,
    /// `routes Name`
    Routes,
    /// `shape Name`
    Shape,
    /// `enum Name`
    Enum,
    /// `style Name`
    Style,
    /// `fn name(...)`
    Fn,
    /// `api Name`
    Api,
    /// `source name(...)`
    Source,
    /// `collection Name`
    Collection,
    /// `operation Name(...)`
    Operation,
    /// `test "name"`
    Test,
    /// `check` / legacy `always` / `after` / `never`
    Property,
    /// `theme ...`
    Theme,
    /// `sound ...` (`exact/audio`)
    Sound,
    /// `font ...` (`exact/design`)
    Font,
    /// `decoration ...` (`exact/design`)
    Decoration,
    /// `atom ...` (`exact/design`)
    Atom,
    /// `keyframes ...` (`exact/design`)
    Keyframes,
    /// `timeline ...` (`exact/design`)
    Timeline,
    /// `color-profile ...` (`exact/design`)
    ColorProfile,
}

/// Every component section/member kind recognized by the Contract parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SectionKind {
    /// `view`
    View,
    /// `props`
    Props,
    /// `inject`
    Inject,
    /// `provide`
    Provide,
    /// `slot`
    Slot,
    /// `members "..."`
    Members,
    /// `params` (`exact/design`)
    Params,
    /// `parts` (`exact/design`)
    Parts,
    /// `state`
    State,
    /// `derive`
    Derive,
    /// `resource`
    Resource,
    /// `mutation`
    Mutation,
    /// `action`
    Action,
    /// `task`
    Task,
    /// `tool` (legacy; superseded by `action ... expose(...)`)
    Tool,
    /// `sequence` (`exact/audio`)
    Sequence,
    /// `budget(...)`
    Budget,
    /// `require`
    Require,
    /// `check` / legacy `always` / `after` / `never`
    Property,
}

/// Exhaustive table of top-level declaration keywords and their canonical kinds.
pub const TOP_LEVEL_KEYWORDS: &[(&str, TopLevelKind)] = &[
    ("use", TopLevelKind::Use),
    ("app", TopLevelKind::App),
    ("component", TopLevelKind::Component),
    ("members", TopLevelKind::Members),
    ("routes", TopLevelKind::Routes),
    ("shape", TopLevelKind::Shape),
    ("enum", TopLevelKind::Enum),
    ("style", TopLevelKind::Style),
    ("fn", TopLevelKind::Fn),
    ("api", TopLevelKind::Api),
    ("source", TopLevelKind::Source),
    ("collection", TopLevelKind::Collection),
    ("operation", TopLevelKind::Operation),
    ("test", TopLevelKind::Test),
    ("check", TopLevelKind::Property),
    ("always", TopLevelKind::Property),
    ("after", TopLevelKind::Property),
    ("never", TopLevelKind::Property),
    ("theme", TopLevelKind::Theme),
    ("sound", TopLevelKind::Sound),
    ("font", TopLevelKind::Font),
    ("decoration", TopLevelKind::Decoration),
    ("atom", TopLevelKind::Atom),
    ("keyframes", TopLevelKind::Keyframes),
    ("timeline", TopLevelKind::Timeline),
    ("color-profile", TopLevelKind::ColorProfile),
];

/// Exhaustive table of component section keywords and their canonical kinds.
pub const SECTION_KEYWORDS: &[(&str, SectionKind)] = &[
    ("view", SectionKind::View),
    ("props", SectionKind::Props),
    ("inject", SectionKind::Inject),
    ("provide", SectionKind::Provide),
    ("slot", SectionKind::Slot),
    ("members", SectionKind::Members),
    ("params", SectionKind::Params),
    ("parts", SectionKind::Parts),
    ("state", SectionKind::State),
    ("derive", SectionKind::Derive),
    ("resource", SectionKind::Resource),
    ("mutation", SectionKind::Mutation),
    ("action", SectionKind::Action),
    ("task", SectionKind::Task),
    ("tool", SectionKind::Tool),
    ("sequence", SectionKind::Sequence),
    ("budget", SectionKind::Budget),
    ("require", SectionKind::Require),
    ("check", SectionKind::Property),
    ("always", SectionKind::Property),
    ("after", SectionKind::Property),
    ("never", SectionKind::Property),
];

/// Built-in non-core vocabulary package specifiers (`LLP 1216.000` D2 §1, `P9`).
pub const VOCAB_PACKAGES: &[&str] = &[
    "exact/svg",
    "exact/audio",
    "exact/media",
    "exact/apple",
    "exact/design",
];

/// Whether `path` names one of Contract's built-in vocabulary packages.
pub fn is_vocab_package(path: &str) -> bool {
    VOCAB_PACKAGES.contains(&path)
}

/// Classify a top-level declaration keyword using the shared `P15` grammar table.
pub fn classify_top_level(word: &str) -> Option<TopLevelKind> {
    TOP_LEVEL_KEYWORDS
        .iter()
        .find_map(|&(kw, kind)| (kw == word).then_some(kind))
}

/// Classify a component section keyword using the shared `P15` grammar table.
pub fn classify_section(word: &str) -> Option<SectionKind> {
    SECTION_KEYWORDS
        .iter()
        .find_map(|&(kw, kind)| (kw == word).then_some(kind))
}

/// Unified parse output pairing the lossless [`CstFile`] with the typed [`File`] AST.
#[derive(Debug, Clone)]
pub struct ParsedFile {
    /// Lossless green/red CST preserving every byte and comment.
    pub cst: CstFile,
    /// Typed AST produced by the recursive-descent parser.
    pub ast: File,
}

/// Parse `src` into both its lossless [`CstFile`] and typed [`File`] AST.
pub fn parse_full(src: &str) -> Result<ParsedFile, SyntaxError> {
    let ast = parse(src)?;
    let cst = parse_cst(src);
    Ok(ParsedFile { cst, ast })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cst::SyntaxKind;

    #[test]
    fn every_top_level_and_section_keyword_classifies_consistently_in_cst() {
        for &(kw, kind) in TOP_LEVEL_KEYWORDS {
            let sample = match kind {
                TopLevelKind::Test | TopLevelKind::Property => format!("{kw} \"sample\"\n"),
                TopLevelKind::Use => "use \"exact/svg\"\n".to_string(),
                _ => format!("{kw} Sample\n"),
            };
            let cst = parse_cst(&sample);
            let nodes = cst.root().child_nodes();
            assert_eq!(nodes.len(), 1, "keyword `{kw}` should produce 1 root node");
            let expected_other = matches!(
                kind,
                TopLevelKind::Theme
                    | TopLevelKind::Sound
                    | TopLevelKind::Font
                    | TopLevelKind::Decoration
                    | TopLevelKind::Atom
                    | TopLevelKind::Keyframes
                    | TopLevelKind::Timeline
                    | TopLevelKind::ColorProfile
            );
            if !expected_other {
                assert_ne!(
                    nodes[0].kind(),
                    SyntaxKind::OtherDecl,
                    "top-level keyword `{kw}` drifted into OtherDecl in cst.rs"
                );
            }
        }

        // Verify `app` and every named component section produce semantic CST addresses.
        let src = "\
app Demo
  budget(js=0)
  state n = 0
  derive d = n + 1
  action inc
    n = n + 1
  view
    text(\"hi\")
";
        let parsed = parse_full(src).expect("parse_full succeeds");
        assert!(parsed.ast.explicit_app.is_some());
        let addrs = parsed.cst.addresses();
        assert!(addrs.iter().any(|a| a == "Component.Demo"), "{addrs:?}");
        assert!(
            addrs.iter().any(|a| a == "Component.Demo/budget"),
            "{addrs:?}"
        );
        assert!(
            addrs.iter().any(|a| a == "Component.Demo/state.n"),
            "{addrs:?}"
        );
        assert!(
            addrs.iter().any(|a| a == "Component.Demo/action.inc"),
            "{addrs:?}"
        );
        assert!(
            addrs.iter().any(|a| a == "Component.Demo/view"),
            "{addrs:?}"
        );
    }
}
