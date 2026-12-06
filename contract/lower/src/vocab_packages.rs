//! `P15` core-vs-package vocabulary boundary (`LLP 1217.000` D2 §1, `P9`).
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

/// Classify a top-level declaration keyword into its vocabulary package,
/// sharing the `P15` grammar table in [`contract_syntax::grammar`].
pub fn top_level_package(keyword: &str) -> VocabPackage {
    use contract_syntax::grammar::{classify_top_level, TopLevelKind};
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

/// Enforce explicit vocabulary package imports (`use "exact/svg"`, `use "exact/audio"`,
/// `use "exact/media"`, `use "exact/apple"`, `use "exact/design"`) on Exact 3 `app` files
/// and any file that opts into vocabulary package imports (`LLP 1217.000` D2 §1, `P9`).
pub(crate) fn enforce_vocab_packages(file: &File, errors: &mut Vec<crate::LowerError>) {
    if file.explicit_app.is_none() && file.vocab_imports.is_empty() {
        return;
    }
    let mut reported = std::collections::BTreeSet::new();
    for item in audit_file(file) {
        let pkg_name = item.package.name();
        if !file.vocab_imports.iter().any(|p| p == pkg_name) && reported.insert(pkg_name) {
            errors.push(crate::LowerError {
                id: "lower-vocab-package",
                message: format!(
                    "{} `{}` belongs to vocabulary package `{pkg_name}`: add `use \"{pkg_name}\"` at the top of the file (LLP 1217.000 D2)",
                    item.kind, item.name
                ),
                span: item.span,
            });
        }
    }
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
        let hello_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
        let hello = std::fs::read_to_string(&hello_path).expect("read apps/hello/app.contract");
        let file = contract_syntax::parse(&hello).expect("parse hello");
        let non_core = audit_file(&file);
        assert!(
            non_core.is_empty(),
            "apps/hello must link zero non-core vocabulary packages: {non_core:?}"
        );
    }

    #[test]
    fn w1_enforced_vocab_packages_refuse_missing_import_and_admit_explicit_import() {
        let missing_svg = r#"app IconDemo
  view
    svg(width=24, height=24, viewBox="0 0 24 24")
      path(d="M0 0h24v24H0z")
"#;
        let file = contract_syntax::parse(missing_svg).expect("parse missing svg");
        let mut errs = Vec::new();
        enforce_vocab_packages(&file, &mut errs);
        assert_eq!(
            errs.len(),
            1,
            "expected 1 missing vocab package error: {errs:?}"
        );
        assert_eq!(errs[0].id, "lower-vocab-package");
        assert!(
            errs[0].message.contains("use \"exact/svg\""),
            "{}",
            errs[0].message
        );

        let with_svg = format!("use \"exact/svg\"\n{missing_svg}");
        let file_ok = contract_syntax::parse(&with_svg).expect("parse with svg");
        let mut errs_ok = Vec::new();
        enforce_vocab_packages(&file_ok, &mut errs_ok);
        assert!(
            errs_ok.is_empty(),
            "explicit `use \"exact/svg\"` must pass: {errs_ok:?}"
        );

        let bogus = "use \"exact/nonexistent\"\napp Bad\n  view\n    text(\"hi\")\n";
        let err = contract_syntax::parse(bogus).unwrap_err();
        assert_eq!(err.id, "syntax-unknown-vocab-package");
    }
}
