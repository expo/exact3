//! `P15` core-vs-package vocabulary boundary (`LLP 1216.000` D2 §1, `P9`).
//!
//! Partitions Contract's top-level declarations, component sections, and view tags into:
//! - [`VocabPackage::Core`]: <= 10 top-level forms, <= 8 component sections, and live UI tags
//! - Typed vocabulary packages (`exact/svg`, `exact/audio`, `exact/media`, `exact/apple`,
//!   `exact/design`) that carry 0 B cost when unused (`P9`).

use contract_syntax::{File, Node, Span};

/// Vocabulary package owning a language construct or view tag.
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

/// Core Contract top-level forms (`<= 10`, `LLP 1216.000` D2 §1).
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

/// Core Contract component sections (`<= 8`, `LLP 1216.000` D2 §1).
pub const CORE_SECTIONS: &[&str] = &[
    "props", "state", "derive", "action", "resource", "mutation", "task", "view",
];

/// Classify a top-level declaration keyword into its vocabulary package.
pub fn top_level_package(keyword: &str) -> VocabPackage {
    match keyword {
        "use" | "app" | "component" | "routes" | "shape" | "enum" | "fn" | "style" | "api"
        | "source" | "collection" | "operation" | "test" | "check" | "always" | "after"
        | "never" | "theme" => VocabPackage::Core,
        "sound" => VocabPackage::Audio,
        "font" | "decoration" | "atom" | "keyframes" | "timeline" | "color-profile" | "members" => {
            VocabPackage::Design
        }
        _ => VocabPackage::Design,
    }
}

/// Classify a component section keyword into its vocabulary package.
pub fn section_package(keyword: &str) -> VocabPackage {
    match keyword {
        "props" | "state" | "derive" | "action" | "resource" | "mutation" | "task" | "view"
        | "provide" | "inject" | "slot" | "check" | "requires" | "always" | "after" | "never"
        | "tool" => VocabPackage::Core,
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
    pub span: Span,
}

/// Audit a parsed [`File`] and report every non-core vocabulary package item it uses.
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
        for node in Node::walk(&c.view) {
            if let Node::Element { tag, span, .. } = node {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_grammar_stays_within_rfc_surface_budgets() {
        assert!(
            CORE_TOP_LEVEL.len() <= 10,
            "core top-level forms exceeded 10: {}",
            CORE_TOP_LEVEL.len()
        );
        assert!(
            CORE_SECTIONS.len() <= 8,
            "core component sections exceeded 8: {}",
            CORE_SECTIONS.len()
        );
    }

    #[test]
    fn every_live_compiler_tag_is_classified_and_w1_seeded_unknown_fails() {
        for (tag, _) in crate::vocab::tags() {
            assert!(
                tag_package(tag).is_some(),
                "live compiler tag `{tag}` is missing from P15 vocab_packages::tag_package"
            );
        }
        // W1 seeded fault: an unknown tag must NOT be silently classified.
        assert_eq!(tag_package("unclassified-seeded-tag"), None);
    }

    #[test]
    fn hello_uses_zero_non_core_package_items() {
        let hello = include_str!("../../../apps/hello/app.contract");
        let file = contract_syntax::parse(hello).expect("parse hello");
        let non_core = audit_file(&file);
        assert!(
            non_core.is_empty(),
            "apps/hello must link zero non-core vocabulary packages: {non_core:?}"
        );
    }
}
