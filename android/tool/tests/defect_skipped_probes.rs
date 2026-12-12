//! Seeded defect witness for `skipped-android-probes-android` (`LLP 1207` D7):
//! audits the live Android probe inventory across `loop/tables/units/`, verifies that ignored
//! Android SDK/APK probes, skipped `android-shell` JVM filters, and `#[cfg(exact_native)]`
//! Android hybrid probes all have active scheduled checks, enforces fail-closed probe
//! transcript verification, and refuses seeded skipped/disappeared/silenced Android probes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const SEED_NAME: &str = "android-skipped-probe";

const REQUIRED_ANDROID_UNITS: &[&str] = &[
    "android-hybrid",
    "android-hybrid-images",
    "android-session",
    "android-session-delivery",
    "android-shell",
    "android-shell-jvm",
    "android-tool",
    "android-tool-apk",
    "android-tool-game",
    "text-android",
    "game-android-mobile-soak",
    "game-android-vulkan-executor",
    "store-native-android-hourly",
    "modules-betapkg-s2-android",
];

const REQUIRED_NATIVE_CFGS: &[&str] = &[
    "exact_native",
    "exact_scene_admission",
    "exact_typography",
    "exact_canvas_images",
    "exact_video",
    "exact_dialogs",
];

#[derive(Clone, Debug)]
struct AndroidUnit {
    id: String,
    check: String,
    awaited: bool,
}

#[derive(Clone, Debug)]
struct ProbeCensus {
    units: BTreeMap<String, AndroidUnit>,
    apk_ignored_probes: Vec<String>,
    game_ignored_probes: Vec<String>,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical repo root")
}

/// Extract every `#[ignore ...]` test function name declared in a Rust test source file.
fn discover_ignored_probes(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending_ignore = false;
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.starts_with("#[ignore") {
            pending_ignore = true;
            continue;
        }
        if !pending_ignore {
            continue;
        }
        if line.is_empty() || line.starts_with("//") || line.starts_with("#[") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("fn ") {
            if let Some(name) = rest.split('(').next().map(str::trim) {
                if !name.is_empty() {
                    found.push(name.to_owned());
                }
            }
        }
        pending_ignore = false;
    }
    found
}

fn load_live_census(root: &Path) -> ProbeCensus {
    let units_dir = root.join("loop/tables/units");
    let mut units = BTreeMap::new();
    for entry in fs::read_dir(&units_dir).expect("read loop/tables/units") {
        let path = entry.expect("unit entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("toml") {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("unit stem")
            .to_owned();
        if !REQUIRED_ANDROID_UNITS.contains(&id.as_str()) {
            continue;
        }
        let raw = fs::read_to_string(&path).expect("read unit toml");
        let parsed: toml::Value = toml::from_str(&raw).expect("parse unit toml");
        let check = parsed
            .get("check")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let awaited = parsed.get("awaited").is_some();
        units.insert(id.clone(), AndroidUnit { id, check, awaited });
    }

    let apk_src = fs::read_to_string(root.join("android/tool/tests/apk.rs"))
        .expect("read android/tool/tests/apk.rs");
    let game_src = fs::read_to_string(root.join("android/tool/tests/game.rs"))
        .expect("read android/tool/tests/game.rs");
    let apk_ignored_probes = discover_ignored_probes(&apk_src);
    let game_ignored_probes = discover_ignored_probes(&game_src);

    assert!(
        !apk_ignored_probes.is_empty(),
        "expected ignored Android SDK probes in android/tool/tests/apk.rs"
    );
    assert!(
        !game_ignored_probes.is_empty(),
        "expected ignored Android game APK probes in android/tool/tests/game.rs"
    );

    ProbeCensus {
        units,
        apk_ignored_probes,
        game_ignored_probes,
    }
}

fn extract_skip_filters(check: &str) -> Vec<String> {
    let words: Vec<&str> = check.split_whitespace().collect();
    let mut skipped = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if words[i] == "--skip" {
            if let Some(filter) = words.get(i + 1) {
                skipped.push((*filter).to_owned());
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    skipped
}

fn check_ignored_probe_unit(
    census: &ProbeCensus,
    unit_id: &str,
    target_flag: &str,
    ignored_probes: &[String],
) -> Result<(), String> {
    let unit = census
        .units
        .get(unit_id)
        .ok_or_else(|| format!("missing required Android probe unit: {unit_id}"))?;
    if unit.awaited {
        return Err(format!(
            "Android probe unit {unit_id} is silenced by awaited"
        ));
    }
    if !unit.check.contains(target_flag) {
        return Err(format!(
            "Android probe unit {unit_id} does not select {target_flag}"
        ));
    }
    let runs_ignored = unit.check.contains("--include-ignored") || unit.check.contains("--ignored");
    if !ignored_probes.is_empty() && !runs_ignored {
        return Err(format!(
            "Android probe skipped while check exited 0: {unit_id} omits --include-ignored/--ignored for {:?}",
            ignored_probes
        ));
    }
    Ok(())
}

fn audit_android_probe_schedule(census: &ProbeCensus) -> Result<(), String> {
    for &unit_id in REQUIRED_ANDROID_UNITS {
        let unit = census
            .units
            .get(unit_id)
            .ok_or_else(|| format!("missing required Android probe unit: {unit_id}"))?;
        if unit.check.trim().is_empty() {
            return Err(format!("Android probe unit {unit_id} has an empty check"));
        }
        if unit.awaited {
            return Err(format!(
                "Android probe unit {unit_id} is silenced by awaited"
            ));
        }
    }

    check_ignored_probe_unit(
        census,
        "android-tool-apk",
        "--test apk",
        &census.apk_ignored_probes,
    )?;
    check_ignored_probe_unit(
        census,
        "android-tool-game",
        "--test game",
        &census.game_ignored_probes,
    )?;

    // Every filter skipped by the blocking `android-shell` unit must be actively run by
    // `android-shell-jvm` without re-skipping it.
    let shell = &census.units["android-shell"];
    let shell_jvm = census
        .units
        .get("android-shell-jvm")
        .ok_or_else(|| "missing required Android probe unit: android-shell-jvm".to_owned())?;
    let skipped = extract_skip_filters(&shell.check);
    if skipped.is_empty() {
        return Err("expected android-shell to partition JVM filters via --skip".to_owned());
    }
    let jvm_after_sep = shell_jvm
        .check
        .split_once(" -- ")
        .map(|(_, tail)| tail)
        .unwrap_or("");
    let jvm_tokens: BTreeSet<&str> = jvm_after_sep.split_whitespace().collect();
    let jvm_skipped: BTreeSet<String> =
        extract_skip_filters(&shell_jvm.check).into_iter().collect();
    let uncovered: Vec<String> = skipped
        .into_iter()
        .filter(|filter| !jvm_tokens.contains(filter.as_str()) || jvm_skipped.contains(filter))
        .collect();
    if !uncovered.is_empty() {
        return Err(format!(
            "skipped Android shell probes {:?} lack an active scheduled unit",
            uncovered
        ));
    }

    // `android-hybrid-images` must pass every `#[cfg(...)]` gate so native Android probes
    // cannot silently compile out while `cargo test -p exact-android` still exits 0.
    let hybrid_images = &census.units["android-hybrid-images"];
    for &cfg_name in REQUIRED_NATIVE_CFGS {
        let flag = format!("--cfg {cfg_name}");
        if !hybrid_images.check.contains(&flag) {
            return Err(format!(
                "android-hybrid-images omitted required probe cfg: {cfg_name}"
            ));
        }
    }

    // `android-session-delivery` must enable the `delivery` feature gate.
    let session_delivery = &census.units["android-session-delivery"];
    if !session_delivery.check.contains("--features delivery") {
        return Err("android-session-delivery omitted --features delivery".to_owned());
    }

    Ok(())
}

/// Fail-closed verifier for a `cargo test` libtest observation transcript from an Android probe
/// check that exited 0. Refuses any skipped (`ignored`) probe, missing expected probe name, or
/// zero-passed execution even when the process exited 0.
fn verify_probe_transcript(
    unit_id: &str,
    exit_code: i32,
    transcript: &str,
    expected_probes: &[String],
) -> Result<(), String> {
    if exit_code != 0 {
        return Err(format!("{unit_id} exited {exit_code}"));
    }
    let mut passed_names = BTreeSet::new();
    let mut ignored_names = Vec::new();
    let mut summary_passed = 0usize;
    let mut summary_ignored = 0usize;
    let mut saw_summary = false;

    for raw_line in transcript.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("test ") {
            if let Some(name) = rest.strip_suffix(" ... ok") {
                passed_names.insert(name.trim().to_owned());
            } else if let Some(name) = rest.strip_suffix(" ... ignored") {
                ignored_names.push(name.trim().to_owned());
            } else if let Some((name, status)) = rest.split_once(" ... ") {
                if status.starts_with("ignored") {
                    ignored_names.push(name.trim().to_owned());
                }
            }
        }
        if let Some(rest) = line.strip_prefix("test result: ok.") {
            saw_summary = true;
            for part in rest.split(';') {
                let mut words = part.split_whitespace();
                if let (Some(count_str), Some(label)) = (words.next(), words.next()) {
                    if let Ok(count) = count_str.parse::<usize>() {
                        match label {
                            "passed" => summary_passed += count,
                            "ignored" => summary_ignored += count,
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    if !saw_summary {
        return Err(format!(
            "Android probe skipped while check exited 0: {unit_id} emitted no libtest summary"
        ));
    }
    if summary_ignored > 0 || !ignored_names.is_empty() {
        return Err(format!(
            "Android probe skipped while check exited 0: {unit_id} ignored {} required probe(s) ({:?})",
            summary_ignored.max(ignored_names.len()),
            ignored_names
        ));
    }
    if summary_passed == 0 {
        return Err(format!(
            "Android probe skipped while check exited 0: {unit_id} passed 0 probes"
        ));
    }
    for probe in expected_probes {
        if !passed_names.contains(probe) {
            return Err(format!(
                "Android probe disappeared while check exited 0: {unit_id} missing expected probe {probe}"
            ));
        }
    }
    Ok(())
}

fn synthetic_passing_transcript(probes: &[String]) -> String {
    let mut out = format!("running {} tests\n", probes.len());
    for probe in probes {
        out.push_str(&format!("test {probe} ... ok\n"));
    }
    out.push_str(&format!(
        "\ntest result: ok. {} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s\n",
        probes.len()
    ));
    out
}

#[test]
fn android_probe_census_refuses_skipped_missing_and_silenced_probes() {
    let root = repo_root();
    let census = load_live_census(&root);

    // 1. The live Android probe schedule in this repository must pass clean.
    audit_android_probe_schedule(&census).expect("live Android probe schedule must be complete");

    let apk_ok = synthetic_passing_transcript(&census.apk_ignored_probes);
    verify_probe_transcript("android-tool-apk", 0, &apk_ok, &census.apk_ignored_probes)
        .expect("complete android-tool-apk transcript must pass");

    let game_ok = synthetic_passing_transcript(&census.game_ignored_probes);
    verify_probe_transcript(
        "android-tool-game",
        0,
        &game_ok,
        &census.game_ignored_probes,
    )
    .expect("complete android-tool-game transcript must pass");

    // 2. Seed 1 (primary defect seed): `android-tool-apk` drops `--include-ignored` so all
    //    real Android SDK APK probes are silently marked ignored while `cargo test` exits 0.
    let mut skipped_apk_census = census.clone();
    skipped_apk_census
        .units
        .get_mut("android-tool-apk")
        .unwrap()
        .check = "cargo test --locked -p exact-android-tool --test apk -- --nocapture".to_owned();
    let schedule_err = audit_android_probe_schedule(&skipped_apk_census)
        .expect_err("seeded drop of --include-ignored on android-tool-apk must fail");
    assert!(
        schedule_err.contains("Android probe skipped while check exited 0"),
        "unexpected schedule error: {schedule_err}"
    );

    let mut skipped_transcript = format!("running {} tests\n", census.apk_ignored_probes.len() + 1);
    skipped_transcript.push_str("test seeded_new_optional_symbols_are_refused ... ok\n");
    for probe in &census.apk_ignored_probes {
        skipped_transcript.push_str(&format!(
            "test {probe} ... ignored, requires the Android SDK\n"
        ));
    }
    skipped_transcript.push_str(&format!(
        "\ntest result: ok. 1 passed; 0 failed; {} ignored; 0 measured; 0 filtered out; finished in 0.01s\n",
        census.apk_ignored_probes.len()
    ));
    let transcript_err = verify_probe_transcript(
        "android-tool-apk",
        0,
        &skipped_transcript,
        &census.apk_ignored_probes,
    )
    .expect_err("exit-0 transcript with ignored Android APK probes must be refused");
    assert!(
        transcript_err.contains("Android probe skipped while check exited 0"),
        "unexpected transcript error: {transcript_err}"
    );
    eprintln!("seed refused: android-skipped-probe :: {transcript_err}");

    // 3. Seed 2: a required Android game APK probe disappears from an exit-0 transcript
    //    while another non-ignored test still passes.
    let dropped_game_transcript = "running 1 test\ntest non_ignored_helper ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s\n";
    let missing_err = verify_probe_transcript(
        "android-tool-game",
        0,
        dropped_game_transcript,
        &census.game_ignored_probes,
    )
    .expect_err("exit-0 transcript missing expected game probe must be refused");
    assert!(
        missing_err.contains("Android probe disappeared while check exited 0"),
        "unexpected missing-probe error: {missing_err}"
    );

    // 4. Seed 3: `android-shell-jvm` drops `jvm::` while `android-shell` still skips it.
    let mut dropped_shell_jvm = census.clone();
    dropped_shell_jvm
        .units
        .get_mut("android-shell-jvm")
        .unwrap()
        .check =
        "cargo test --manifest-path game/Cargo.toml -p exact-android-shell -- jni".to_owned();
    let shell_err = audit_android_probe_schedule(&dropped_shell_jvm)
        .expect_err("dropping jvm:: from android-shell-jvm must be refused");
    assert!(
        shell_err.contains("jvm::"),
        "unexpected shell skip error: {shell_err}"
    );

    // 5. Seed 4: `android-hybrid-images` strips `--cfg exact_native`, silently compiling out
    //    native Android hybrid probes while `cargo test -p exact-android` still exits 0.
    let mut stripped_cfg = census.clone();
    stripped_cfg
        .units
        .get_mut("android-hybrid-images")
        .unwrap()
        .check = "cargo test -p exact-android".to_owned();
    let cfg_err = audit_android_probe_schedule(&stripped_cfg)
        .expect_err("stripping --cfg exact_native must be refused");
    assert!(
        cfg_err.contains("exact_native"),
        "unexpected cfg error: {cfg_err}"
    );

    // 6. Seed 5: silencing an Android probe unit with `awaited` is refused.
    let mut awaited_apk = census.clone();
    awaited_apk
        .units
        .get_mut("android-tool-apk")
        .unwrap()
        .awaited = true;
    let awaited_err = audit_android_probe_schedule(&awaited_apk)
        .expect_err("silencing android-tool-apk with awaited must be refused");
    assert!(
        awaited_err.contains("silenced by awaited"),
        "unexpected awaited error: {awaited_err}"
    );

    // Keep seed identifier explicitly bound so refactors cannot drift silently.
    assert_eq!(SEED_NAME, "android-skipped-probe");
}
