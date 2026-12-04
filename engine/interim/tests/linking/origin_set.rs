//! A product whose plan has no origin collection pays nothing for one (LLP 1172 P9): it
//! links no code of the origin path, and the origin path's code compiled into a crate it
//! shares leaves that product's text as it is on `main`. Each crate compiles as one unit
//! before the link, so code the link drops can still change how the code it keeps is
//! inlined; only a build of both trees shows that.

use super::*;
use std::collections::BTreeMap;

#[path = "origin_styled.rs"]
mod styled;

/// What only an origin collection reaches: the collection plan's admission (a set's
/// argument check among it) and the runner's origin capture and fold.
const ORIGIN_PATH: &[&str] = &["exact_plan::collection::", "exact_runner::runner::origin::"];

/// Products whose plans have no origin collection: one with no list and one with a list.
const PLAIN: [&str; 2] = ["core-host", "list-without-seek"];

/// The origin path's code among `demangled` symbols. A type's drop glue is not its code.
fn origin_code(demangled: &str) -> Vec<&str> {
    demangled
        .lines()
        .filter(|line| !line.contains("drop_in_place"))
        .filter(|line| ORIGIN_PATH.iter().any(|path| line.contains(path)))
        .collect()
}

/// The growth of `product`'s text over `control`'s, by symbol: the byte delta of the
/// whole text, and each symbol whose bytes differ, the largest change first.
fn grown(control: &[(u64, String)], product: &[(u64, String)]) -> (i64, Vec<String>) {
    let mut sizes = BTreeMap::<&str, (i64, i64)>::new();
    for (bytes, name) in control {
        sizes.entry(name).or_default().0 += *bytes as i64;
    }
    for (bytes, name) in product {
        sizes.entry(name).or_default().1 += *bytes as i64;
    }
    let total = sizes.values().map(|(was, is)| is - was).sum();
    let mut changed: Vec<_> = (sizes.into_iter())
        .filter(|(_, (was, is))| was != is)
        .map(|(name, (was, is))| (is - was, format!("{:+} B {name} ({was} to {is})", is - was)))
        .collect();
    changed.sort_by_key(|(delta, _)| std::cmp::Reverse(delta.abs()));
    (total, changed.into_iter().map(|(_, row)| row).collect())
}

#[test]
fn the_origin_link_check_refuses_origin_code_and_text_grown_over_main() {
    let fold = "1000 t exact_runner::runner::origin::fold::merged";
    let admission = "1001 t <exact_plan::collection::Declaration>::set_fields";
    let glue = "1002 t core::ptr::drop_in_place::<exact_runner::runner::origin::Point>";
    assert_eq!(
        origin_code(&format!("{fold}\n{admission}\n{glue}")),
        [fold, admission]
    );
    let main = [(
        24_801,
        "<exact_plan::generated::Plan>::decode_from".to_owned(),
    )];
    // The shape a set check compiled into the plan crate gave every product.
    let set_in_plan_crate = [(24_806, main[0].1.clone())];
    let (delta, changed) = grown(&main, &set_in_plan_crate);
    assert_eq!(delta, 5);
    assert_eq!(
        changed,
        ["+5 B <exact_plan::generated::Plan>::decode_from (24801 to 24806)"]
    );
    assert_eq!(grown(&main, &main), (0, vec![]));
    assert_eq!(grown(&set_in_plan_crate, &main).0, -5);
}

#[test]
#[ignore = "builds products with no origin collection here and on main"]
fn products_with_no_origin_collection_match_main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let main = Command::new("git")
        .current_dir(&root)
        .args(["rev-parse", "--verify", "main"])
        .output()
        .unwrap();
    assert!(main.status.success(), "resolve the main control revision");
    let main = String::from_utf8(main.stdout).unwrap();
    let mut args = vec![
        "build",
        "--locked",
        "-p",
        "exact-engine-interim",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
    ];
    let levels = ["exact-kernel", "exact-runner"]
        .map(|package| format!("profile.release.package.{package}.opt-level=3"));
    for level in &levels {
        args.extend(["--config", level.as_str()]);
    }
    for name in PLAIN {
        args.extend(["--example", name]);
    }
    let here = tools::artifacts(cargo_at(&root, &scratch_parent(&root), false).args(&args));
    let control = archive_main(&root, main.trim());
    let target = control.path().join("target");
    let there = tools::artifacts(cargo_at(control.path(), &target, false).args(&args));
    let output = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    for name in PLAIN {
        let (product, base) = (&here[name], &there[name]);
        let demangled = demangled_symbols(product);
        let linked = origin_code(&demangled);
        if !linked.is_empty() {
            failures.push(format!("{name} links the origin path: {linked:?}"));
        }
        let stripped = |binary: &Path, side: &str| {
            let into = output.path().join(format!("{side}-{name}"));
            stripped_bytes(binary, &into);
            sections(&into)
        };
        let (is, was) = (stripped(product, "here"), stripped(base, "main"));
        for ((section, bytes), (_, before)) in is.iter().zip(&was) {
            // The page padding after the RELRO segment holds nothing: it grows by what the
            // content before it shrinks.
            if bytes > before && section != ".relro_padding" {
                failures.push(format!("{name} {section} grew from {before} to {bytes} B"));
            }
        }
        let (delta, changed) = grown(&named_text(base), &named_text(product));
        println!(
            "{name}: text {delta:+} B over main, {} symbols changed",
            changed.len()
        );
        for row in changed.iter().take(12) {
            println!("{name}: {row}");
        }
        if delta > 0 || is.len() != was.len() {
            let rows = changed.iter().take(12).cloned().collect::<Vec<_>>();
            failures.push(format!(
                "{name} grew {delta:+} B of text over main; keep origin collection code out of \
                 the crates every product compiles (an #[inline] or generic entry point): {rows:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
