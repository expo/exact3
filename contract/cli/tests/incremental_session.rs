//! Session-owned Layer 1 incremental cache, byte-identity, concurrent overlay isolation,
//! and W10 1-file edit verification (`LLP 1243.003` D1–D3).

use contract::CompileSession;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact3-inc-session-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_multi_screen_app(dir: &Path, screens: usize) {
    let mut uses = String::new();
    let mut routes = String::from("routes nav\n");
    let view = String::from("component App\n  view\n    column\n      outlet\n");
    for i in 0..screens {
        let screen_file = format!("screen_{i}.contract");
        let comp = format!("Screen{i}");
        let route_name = format!("s{i}");
        let pattern = if i == 0 {
            "/".to_string()
        } else {
            format!("/s{i}")
        };
        uses.push_str(&format!("use {comp} from \"./{screen_file}\"\n"));
        routes.push_str(&format!("  {route_name} \"{pattern}\" {comp}\n"));
        let screen_src = format!(
            "component {comp}\n  state count = {i}\n  action inc\n    count = count + 1\n  view\n    column\n      text \"Screen {i}: ${{count}}\"\n      button \"+\" press=inc\n"
        );
        fs::write(dir.join(&screen_file), screen_src).unwrap();
    }
    let app_src = format!("{uses}\n{routes}\n{view}");
    fs::write(dir.join("app.contract"), app_src).unwrap();
}

/// W10 (`1243.003/warm-dev-and-preflight`): editing 1 file of a 128-screen app inside a warm
/// `CompileSession` parses **exactly 1** file (`file_misses == 1`, `file_hits == 128`) and
/// produces a `.plan` byte-for-byte identical to a fresh cold build.
#[test]
fn warm_session_parses_exactly_one_file_on_128_screen_edit_and_is_byte_identical() {
    let tmp = TempDir::new("w10-128");
    write_multi_screen_app(tmp.path(), 128);
    let entry = tmp.path().join("app.contract");

    let mut session = CompileSession::new();
    let cold_plan = session.compile_path(&entry).expect("cold compile");
    let cold_stats = session.cache_stats();
    assert_eq!(
        cold_stats.file_misses, 129,
        "cold compile parses 128 screens + app.contract"
    );
    assert_eq!(cold_stats.file_hits, 0);

    // Edit exactly 1 screen file (screen_42.contract) and rebuild in the same session.
    let edited_path = tmp.path().join("screen_42.contract");
    fs::write(
        &edited_path,
        "component Screen42\n  state count = 420\n  action inc\n    count = count + 2\n  view\n    column\n      text \"Edited Screen 42: ${count}\"\n      button \"+2\" press=inc\n",
    )
    .unwrap();

    session.reset_cache_stats();
    let warm_plan = session.compile_path(&entry).expect("warm compile");
    let warm_stats = session.cache_stats();
    assert_eq!(
        warm_stats.file_misses, 1,
        "1-file edit on 128-screen app must parse exactly 1 file (got {warm_stats:?})"
    );
    assert_eq!(
        warm_stats.file_hits, 128,
        "the 128 unchanged files must hit the Layer 1 cache (got {warm_stats:?})"
    );

    // Byte-for-byte identical to a completely fresh cold compile!
    let fresh_plan = CompileSession::new()
        .compile_path(&entry)
        .expect("fresh compile");
    assert_eq!(
        warm_plan.encode(),
        fresh_plan.encode(),
        "warm CompileSession plan must be byte-for-byte identical to a fresh build"
    );
    assert_ne!(
        warm_plan.encode(),
        cold_plan.encode(),
        "edit must actually change the compiled plan"
    );
}

/// W1 (`1243.003/incremental-byte-identity`): content-addressed invalidation holds across
/// inline `theme` edits, imported `fn`-body edits, `data` edits (even with unchanged file size),
/// cross-file `fn` name-collision edits, and failure-to-repair edits.
#[test]
fn warm_session_invalidates_honestly_across_theme_fn_collision_data_and_error_recovery() {
    let tmp = TempDir::new("w10-128");
    let entry = tmp.path().join("app.contract");
    let helper = tmp.path().join("helper.contract");
    let data_file = tmp.path().join("items.json");

    fs::write(&data_file, r#"["alpha","beta"]"#).unwrap();
    fs::write(&helper, "fn tag(s: string) -> string = `[${s}]`\n").unwrap();
    fs::write(
        &entry,
        "use tag from \"./helper.contract\"\ndata items: string[] from \"./items.json\"\ntheme\n  ink = #112233\ncomponent App\n  view\n    column\n      for it in items key=it\n        text tag(it) color=\"ink\"\n",
    )
    .unwrap();

    let mut session = CompileSession::new();
    let p0 = session.compile_path(&entry).expect("initial compile");
    let fresh0 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p0.encode(), fresh0.encode());

    // 1. Imported fn-body edit.
    fs::write(&helper, "fn tag(s: string) -> string = `<${s}>`\n").unwrap();
    let p1 = session.compile_path(&entry).expect("after fn body edit");
    let fresh1 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p1.encode(), fresh1.encode());
    assert_ne!(p1.encode(), p0.encode());

    // 2. Inline theme edit.
    fs::write(
        &entry,
        "use tag from \"./helper.contract\"\ndata items: string[] from \"./items.json\"\ntheme\n  ink = #445566\ncomponent App\n  view\n    column\n      for it in items key=it\n        text tag(it) color=\"ink\"\n",
    )
    .unwrap();
    let p2 = session
        .compile_path(&entry)
        .expect("after inline theme edit");
    let fresh2 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p2.encode(), fresh2.encode());
    assert_ne!(p2.encode(), p1.encode());

    // 3. Static data file edit (same length, different bytes — catches mtime/size-only bugs).
    fs::write(&data_file, r#"["gamma","beta"]"#).unwrap();
    let p3 = session.compile_path(&entry).expect("after data edit");
    let fresh3 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p3.encode(), fresh3.encode());
    assert_ne!(p3.encode(), p2.encode());

    // 4. Failure-to-repair edit: syntax error does not poison cache for subsequent repair.
    fs::write(&helper, "fn tag(s: string): string = `[\n").unwrap();
    assert!(
        session.compile_path(&entry).is_err(),
        "broken syntax must fail"
    );
    fs::write(&helper, "fn tag(s: string) -> string = `(${s})`\n").unwrap();
    let p4 = session.compile_path(&entry).expect("after repair");
    let fresh4 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p4.encode(), fresh4.encode());
    assert_ne!(p4.encode(), p3.encode());

    // 5. Cross-file fn name-collision edit (both helper and entry declare a local helper).
    fs::write(
        &helper,
        "fn localHelper() -> string = \"from-helper\"\nfn tag(s: string) -> string = `${localHelper()}:${s}`\n",
    )
    .unwrap();
    fs::write(
        &entry,
        "use tag from \"./helper.contract\"\ndata items: string[] from \"./items.json\"\nfn localHelper() -> string = \"from-app\"\ncomponent App:\n  view:\n    column:\n      text localHelper()\n      for it in items key=it:\n        text tag(it)\n",
    )
    .unwrap();
    let p5 = session
        .compile_path(&entry)
        .expect("after cross-file fn collision");
    let fresh5 = CompileSession::new().compile_path(&entry).unwrap();
    assert_eq!(p5.encode(), fresh5.encode());
}

/// W1 (`1243.003/zero-compiler-thread-locals`): two concurrent `CompileSession` instances
/// with conflicting overlays on the same path produce independent, race-free results.
#[test]
fn concurrent_sessions_with_conflicting_overlays_stay_strictly_isolated() {
    let tmp = TempDir::new("w10-128");
    let entry = tmp.path().join("app.contract");
    fs::write(&entry, "component App\n  view\n    text \"disk\"\n").unwrap();

    let expected_a = contract::compile("component App\n  view\n    text \"overlay-A\"\n")
        .unwrap()
        .encode();
    let expected_b = contract::compile("component App\n  view\n    text \"overlay-B\"\n")
        .unwrap()
        .encode();
    assert_ne!(expected_a, expected_b);

    let entry_a = entry.clone();
    let entry_b = entry.clone();
    let t1 = std::thread::spawn(move || {
        let mut s = CompileSession::new();
        s.set_contract_overlay(&entry_a, "component App\n  view\n    text \"overlay-A\"\n");
        for _ in 0..16 {
            let p = s.compile_path(&entry_a).unwrap();
            assert_eq!(p.encode(), expected_a);
        }
    });
    let t2 = std::thread::spawn(move || {
        let mut s = CompileSession::new();
        s.set_contract_overlay(&entry_b, "component App\n  view\n    text \"overlay-B\"\n");
        for _ in 0..16 {
            let p = s.compile_path(&entry_b).unwrap();
            assert_eq!(p.encode(), expected_b);
        }
    });
    t1.join().unwrap();
    t2.join().unwrap();
}

/// W1 (`1243.003/zero-compiler-thread-locals`, `P12`): asserts that non-test production source
/// under `contract/{syntax,types,analyze,lower,cli}/src` contains **zero** `thread_local!`
/// statics (test-only `#[cfg(test)]` meters and `*tests.rs` files excluded).
#[test]
fn zero_non_test_compiler_thread_locals() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let contract_root = manifest_dir
        .parent()
        .expect("contract/cli has contract/ parent");
    let crates = ["syntax", "types", "analyze", "lower", "cli"];
    let mut violations = Vec::new();
    for krate in crates {
        let src = contract_root.join(krate).join("src");
        collect_non_test_thread_locals(&src, &mut violations);
    }
    assert!(
        violations.is_empty(),
        "P12 violation: found non-test `thread_local!` under contract/: {violations:#?}"
    );
}

fn collect_non_test_thread_locals(dir: &Path, violations: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_non_test_thread_locals(&path, violations);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if fname == "tests.rs" || fname.ends_with("_tests.rs") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let mut cfg_test_pending = false;
        let mut cfg_test_depth: Option<i32> = None;
        let mut brace_depth: i32 = 0;
        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if trimmed.starts_with("#[cfg(test)]") {
                cfg_test_pending = true;
            }
            let opens = line.matches('{').count() as i32;
            let closes = line.matches('}').count() as i32;
            if cfg_test_pending && opens > 0 && cfg_test_depth.is_none() {
                cfg_test_depth = Some(brace_depth);
                cfg_test_pending = false;
            }
            let in_test = cfg_test_depth.is_some() || cfg_test_pending;
            if !in_test && trimmed.contains("thread_local!") {
                violations.push(format!("{}:{}: {}", path.display(), idx + 1, trimmed));
            }
            brace_depth += opens - closes;
            if let Some(depth) = cfg_test_depth {
                if brace_depth <= depth {
                    cfg_test_depth = None;
                }
            }
            if cfg_test_pending && trimmed.ends_with(';') {
                cfg_test_pending = false;
            }
        }
    }
}
