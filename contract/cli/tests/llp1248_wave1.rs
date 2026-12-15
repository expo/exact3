//! LLP 1248 Wave 1 full-graph Plan-byte identity & refusal-ID equivalence gate (`D3`, `W1`, `W4`):
//! - Verifies `apps/hello`, `apps/notes`, `apps/shop`, `apps/caltrain`, `apps/duo-lab`,
//!   `apps/notes/release`, and `apps/web-fixture` compile to **bit-identical Plan bytes**
//!   when their entire source graph is converted to Contract Slate v1!
//! - Verifies `semantics/corpus/refused-*.contract` produces identical refusal diagnostic IDs
//!   after Slate conversion.

use contract_syntax::fmt_slate::format_slate;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_and_convert_dir(src_dir: &Path, dst_dir: &Path) {
    std::fs::create_dir_all(dst_dir).unwrap();
    for entry in std::fs::read_dir(src_dir).unwrap().flatten() {
        let p = entry.path();
        let name = entry.file_name();
        let target = dst_dir.join(&name);
        if p.is_dir() {
            if name == "target" || name == "dist" || name == ".git" {
                continue;
            }
            copy_and_convert_dir(&p, &target);
        } else if p.extension().and_then(|s| s.to_str()) == Some("contract") {
            let text = std::fs::read_to_string(&p).unwrap();
            let converted = format_slate(&text)
                .unwrap_or_else(|e| panic!("format_slate failed on {}: {e}", p.display()));
            std::fs::write(&target, converted).unwrap();
        } else if p.is_file() {
            std::fs::copy(&p, &target).unwrap();
        }
    }
}

#[test]
fn llp1248_wave1_bit_identical_plans_across_flagship_apps() {
    let entries = [
        ("apps/hello", "app.contract"),
        ("apps/notes", "app.contract"),
        ("apps/shop", "app.contract"),
        ("apps/caltrain", "app.contract"),
        ("apps/duo-lab", "app.contract"),
        ("apps/navigation-forms", "app.contract"),
        ("apps/product-tabs", "app.contract"),
        ("apps/forma-starter", "app.contract"),
        ("apps/sdui-demo", "app.contract"),
        ("apps/tier2-text", "app.contract"),
        ("apps/web-fixture", "app.contract"),
        ("apps/web-fixture/counter", "app.contract"),
        ("apps/web-fixture/products", "app.contract"),
        ("apps/web-fixture/long-list", "app.contract"),
    ];
    let tmp = std::env::temp_dir().join(format!("exact-llp1248-w1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    for (idx, (app_rel, entry_file)) in entries.iter().enumerate() {
        let src_dir = root().join(app_rel);
        let before = contract::compile_path(&src_dir.join(entry_file))
            .unwrap_or_else(|e| panic!("baseline compile failed on {app_rel}/{entry_file}: {e:?}"));
        let dst_dir = tmp.join(format!("app-{idx}"));
        copy_and_convert_dir(&src_dir, &dst_dir);
        let after = contract::compile_path(&dst_dir.join(entry_file))
            .unwrap_or_else(|e| panic!("Slate compile failed on {app_rel}/{entry_file}: {e:?}"));
        let before_bytes = before.encode();
        let after_bytes = after.encode();
        assert_eq!(
            before_bytes,
            after_bytes,
            "Plan bytes diverged on {app_rel}/{entry_file}: legacy {} B vs Slate {} B",
            before_bytes.len(),
            after_bytes.len()
        );
        println!(
            "  OK {app_rel}/{entry_file}: bit-identical Plan ({} B)",
            after_bytes.len()
        );
    }

    // Also verify EXCL collection envelopes (`apps/notes/fixtures/local` and `apps/notes/release`) are bit-identical!
    for (idx, app_rel) in ["apps/notes/fixtures/local", "apps/notes/release"]
        .iter()
        .enumerate()
    {
        let src_dir = root().join(app_rel);
        let before = contract::compile_path_collection_mapped(&src_dir.join("app.contract"))
            .unwrap_or_else(|e| panic!("baseline EXCL compile failed on {app_rel}: {e:?}"));
        let dst_dir = tmp.join(format!("excl-{idx}"));
        copy_and_convert_dir(&src_dir, &dst_dir);
        let after = contract::compile_path_collection_mapped(&dst_dir.join("app.contract"))
            .unwrap_or_else(|e| panic!("Slate EXCL compile failed on {app_rel}: {e:?}"));
        assert_eq!(
            before.envelope,
            after.envelope,
            "EXCL bytes diverged on {app_rel}: legacy {} B vs Slate {} B",
            before.envelope.len(),
            after.envelope.len()
        );
        println!(
            "  OK {app_rel}/app.contract: bit-identical EXCL envelope ({} B)",
            after.envelope.len()
        );
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn llp1248_wave1_refused_corpus_keeps_identical_diagnostic_ids() {
    let dir = root().join("semantics/corpus");
    let mut checked = 0usize;
    let mut failures = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.starts_with("refused-") && n.ends_with(".contract"))
                {
                    out.push(p);
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(&dir, &mut files);
    files.sort();
    for path in files {
        let src = std::fs::read_to_string(&path).unwrap();
        let Ok(slate) = format_slate(&src) else {
            continue;
        };
        let r1 = contract::compile(&src).err().map(|e| e.id);
        let r2 = contract::compile(&slate).err().map(|e| e.id);
        if r1 != r2 {
            failures.push(format!(
                "{}: legacy {:?} vs Slate {:?}",
                path.display(),
                r1,
                r2
            ));
        } else {
            checked += 1;
        }
    }
    assert!(
        checked >= 6,
        "expected >= 6 refused-*.contract files checked, got {checked}"
    );
    assert!(
        failures.is_empty(),
        "refusal diagnostic drift:\n{}",
        failures.join("\n")
    );
    println!("  OK semantics/corpus refused-*.contract: {checked} identical diagnostic IDs");
}
