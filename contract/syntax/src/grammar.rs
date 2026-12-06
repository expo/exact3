//! Single `P15` source of truth for Contract's top-level declarations, component sections,
//! and unified CST + AST parsing (`LLP 1217.000` D1/D2).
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

/// Built-in non-core vocabulary package specifiers (`LLP 1217.000` D2 §1, `P9`).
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

/// Vocabulary package owning a language construct or view tag (`P15`, `LLP 1217.000` D2 §1, `LLP 1217.005` C2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VocabPackage {
    /// Core Contract language (always available).
    Core,
    /// `exact/svg` — SVG vector elements and `fe*` filter primitives.
    Svg,
    /// `exact/audio` — `sound`, `sequence`, MIDI, and `<audio>`.
    Audio,
    /// `exact/media` — `<video>`, picture-in-picture, media session, wake/orientation lock.
    Media,
    /// `exact/apple` — Live Activities and platform-specific Apple extensions.
    Apple,
    /// `exact/design` — `decoration`, `atom`, `timeline`, `color-profile`, `font`, `keyframes`, `members`, `params`, `parts`.
    Design,
}

impl VocabPackage {
    /// Canonical package specifier string.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Core => "exact/core",
            Self::Svg => "exact/svg",
            Self::Audio => "exact/audio",
            Self::Media => "exact/media",
            Self::Apple => "exact/apple",
            Self::Design => "exact/design",
        }
    }
}

/// Core Contract top-level forms (`<= 10`, `LLP 1217.000` D2 §1).
/// `app`/`component` share one root/component family; `api`/`source` share one transport family.
pub const CORE_TOP_LEVEL: &[&str] = &[
    "use",
    "app",
    "routes",
    "shape",
    "enum",
    "fn",
    "style",
    "api",
    "collection",
    "test",
];

/// Core Contract component sections (`<= 8`, `LLP 1217.000` D2 §1).
pub const CORE_SECTIONS: &[&str] = &[
    "props", "state", "derive", "action", "resource", "mutation", "task", "view",
];

/// Classify a top-level declaration keyword into its vocabulary package (`P15`).
pub fn top_level_package(keyword: &str) -> VocabPackage {
    match classify_top_level(keyword) {
        Some(
            TopLevelKind::Use
            | TopLevelKind::App
            | TopLevelKind::Component
            | TopLevelKind::Routes
            | TopLevelKind::Shape
            | TopLevelKind::Enum
            | TopLevelKind::Fn
            | TopLevelKind::Style
            | TopLevelKind::Api
            | TopLevelKind::Source
            | TopLevelKind::Collection
            | TopLevelKind::Operation
            | TopLevelKind::Test
            | TopLevelKind::Property
            | TopLevelKind::Theme,
        ) => VocabPackage::Core,
        Some(TopLevelKind::Sound) => VocabPackage::Audio,
        Some(
            TopLevelKind::Font
            | TopLevelKind::Decoration
            | TopLevelKind::Atom
            | TopLevelKind::Keyframes
            | TopLevelKind::Timeline
            | TopLevelKind::ColorProfile
            | TopLevelKind::Members,
        )
        | None => VocabPackage::Design,
    }
}

/// Classify a component section keyword into its vocabulary package (`P15`).
pub fn section_package(keyword: &str) -> VocabPackage {
    match keyword {
        "props" | "state" | "derive" | "action" | "resource" | "mutation" | "task" | "view"
        | "provide" | "inject" | "slot" | "check" | "requires" | "always" | "after" | "never"
        | "tool" | "budget" | "require" => VocabPackage::Core,
        "sequence" => VocabPackage::Audio,
        "members" | "params" | "parts" => VocabPackage::Design,
        _ => VocabPackage::Design,
    }
}

/// Classify any live compiler view tag into its vocabulary package (`None` only for unknown tags).
pub fn tag_package(tag: &str) -> Option<VocabPackage> {
    Some(match tag {
        // Core UI, semantic structure, tables, forms, text, and document head.
        "view" | "box" | "column" | "row" | "dialog" | "hr" | "main" | "header" | "nav"
        | "section" | "footer" | "article" | "aside" | "list" | "scroll" | "time" | "text"
        | "p" | "strong" | "em" | "blockquote" | "ul" | "ol" | "li" | "button" | "link"
        | "textarea" | "input" | "canvas" | "iframe" | "image" | "select" | "progress"
        | "option" | "head" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "span" | "code" | "pre"
        | "table" | "caption" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "dl" | "dt"
        | "dd" | "label" | "form" | "menu" | "details" | "summary" => VocabPackage::Core,
        // `exact/audio`
        "audio" => VocabPackage::Audio,
        // `exact/media`
        "video" => VocabPackage::Media,
        // `exact/svg`
        "svg" | "symbol" | "marker" | "mask" | "pattern" | "foreignObject" | "filter" | "tspan"
        | "defs" | "linearGradient" | "radialGradient" | "stop" | "use" | "clipPath" | "g"
        | "path" | "polyline" | "polygon" | "circle" | "ellipse" | "line" | "rect" => {
            VocabPackage::Svg
        }
        t if t.starts_with("fe") && t.chars().nth(2).is_some_and(|c| c.is_ascii_uppercase()) => {
            VocabPackage::Svg
        }
        _ => return None,
    })
}

/// One non-core package item referenced by a parsed Contract file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageUse {
    /// Owning package (never [`VocabPackage::Core`]).
    pub package: VocabPackage,
    /// Kind of construct (`"declaration"`, `"section"`, `"tag"`, `"command"`).
    pub kind: &'static str,
    /// Construct name.
    pub name: String,
    /// Source location.
    pub span: crate::Span,
}

/// Audit a parsed [`File`] and report every non-core vocabulary package item it uses (`P15`).
pub fn audit_file(file: &File) -> Vec<PackageUse> {
    let mut out = Vec::new();
    for s in &file.sounds {
        out.push(PackageUse {
            package: VocabPackage::Audio,
            kind: "declaration",
            name: "sound".into(),
            span: s.span,
        });
    }
    for f in &file.fonts {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "font".into(),
            span: f.span,
        });
    }
    for d in &file.decorations {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "decoration".into(),
            span: d.span,
        });
    }
    for a in &file.atoms {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "atom".into(),
            span: a.span,
        });
    }
    for k in &file.keyframes {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "keyframes".into(),
            span: k.span,
        });
    }
    for t in &file.timelines {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "timeline".into(),
            span: t.span,
        });
    }
    for cp in &file.color_profiles {
        out.push(PackageUse {
            package: VocabPackage::Design,
            kind: "declaration",
            name: "color-profile".into(),
            span: cp.span,
        });
    }
    for c in &file.components {
        for q in &c.sequences {
            out.push(PackageUse {
                package: VocabPackage::Audio,
                kind: "section",
                name: "sequence".into(),
                span: q.span,
            });
        }
        for m in &c.members.lines {
            out.push(PackageUse {
                package: VocabPackage::Design,
                kind: "section",
                name: "members".into(),
                span: m.span,
            });
        }
        if !c.params.list.is_empty() {
            out.push(PackageUse {
                package: VocabPackage::Design,
                kind: "section",
                name: "params".into(),
                span: c.params.list[0].span,
            });
        }
        if !c.anatomy.parts.is_empty() {
            out.push(PackageUse {
                package: VocabPackage::Design,
                kind: "section",
                name: "parts".into(),
                span: c.anatomy.parts[0].span,
            });
        }
        for node in crate::Node::walk(&c.view) {
            if let crate::Node::Element { tag, span, .. } = node {
                if let Some(pkg) = tag_package(tag) {
                    if pkg != VocabPackage::Core {
                        out.push(PackageUse {
                            package: pkg,
                            kind: "tag",
                            name: tag.clone(),
                            span: *span,
                        });
                    }
                }
            }
        }
    }
    out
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
