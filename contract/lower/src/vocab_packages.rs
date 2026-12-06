//! `P15` core-vs-package vocabulary boundary (`LLP 1217.000` D2 §1, `LLP 1217.005` C2, `P9`).
//!
//! Re-exports the single `P15` vocabulary table from [`contract_syntax::grammar`] so
//! `contract-syntax` (including CST-only `migrate_vnext`), `contract-lower`, and
//! `contract/cli/src/sources.rs` all read one source of truth.

pub use contract_syntax::grammar::{
    audit_file, section_package, tag_package, top_level_package, PackageUse, VocabPackage,
    CORE_SECTIONS, CORE_TOP_LEVEL,
};
use contract_syntax::File;

/// Enforce explicit vocabulary package imports (`use "exact/svg"`, `use "exact/audio"`,
/// `use "exact/media"`, `use "exact/apple"`, `use "exact/design"`) on Exact 3 `app` files
/// and any file that opts into vocabulary package imports (`LLP 1217.000` D2 §1, `P9`).
pub fn enforce_vocab_packages(file: &File, errors: &mut Vec<crate::LowerError>) {
    if file.explicit_app.is_none() && file.vocab_imports.is_empty() {
        return;
    }
    enforce_vocab_packages_unconditional(file, errors);
}

/// Enforce explicit vocabulary package imports for one individual file (`LLP 1217.005` C1.1).
pub fn enforce_vocab_packages_unconditional(file: &File, errors: &mut Vec<crate::LowerError>) {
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
