//! The SDK probes stay ignored in host runs. Ask the compiled APK and game harnesses which
//! probes their scheduled commands actually select, including new ignored tests (LLP 1207 D7).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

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
    "exact_native_views",
    "exact_local_calls",
    "exact_dynamic_colours",
    "exact_scene_admission",
    "exact_typography",
    "exact_canvas_images",
    "exact_video",
    "exact_dialogs",
];

fn active_check(row: &toml::Table) -> Option<&str> {
    if row.contains_key("awaited") {
        return None;
    }
    row.get("check")?
        .as_str()
        .map(str::trim)
        .filter(|check| !check.is_empty())
}

fn command(unit: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../loop/tables/units")
        .join(format!("{unit}.toml"));
    let source = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{unit}: {error}"));
    let row: toml::Table = toml::from_str(&source).unwrap();
    active_check(&row)
        .unwrap_or_else(|| panic!("{unit} has no active check"))
        .to_owned()
}

fn harness(args: &[&str]) -> String {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn listed(args: &[&str]) -> BTreeSet<String> {
    let mut list = vec!["--list"];
    list.extend_from_slice(args);
    harness(&list)
        .lines()
        .filter_map(|line| line.strip_suffix(": test").map(str::to_owned))
        .collect()
}

fn check_selection(target: &str, check: &str, required: &BTreeSet<String>) -> Result<(), String> {
    let words = check.split_ascii_whitespace().collect::<Vec<_>>();
    let ["cargo", "test", "--locked", "-p", "exact-android-tool", "--test", name, "--", args @ ..] =
        words.as_slice()
    else {
        return Err(format!(
            "expected the locked Android {target} test command, got {check}"
        ));
    };
    if *name != target {
        return Err(format!("{target} command selects {name}"));
    }
    if !args
        .iter()
        .any(|arg| matches!(*arg, "--ignored" | "--include-ignored"))
        || args
            .iter()
            .any(|arg| matches!(*arg, "--list" | "--help" | "-h" | "--bench"))
    {
        return Err(format!("{target} will not run ignored probes {required:?}"));
    }
    let selected = listed(args);
    let missing = required.difference(&selected).collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!("{target} filters out {missing:?}"));
    }
    Ok(())
}

#[test]
fn ignored_probes_are_scheduled() {
    let target = env!("CARGO_CRATE_NAME");
    let expected: &[&str] = match target {
        "apk" => &[
            "hourly_builds_an_opted_in_hello_against_its_delivery_row",
            "hourly_links_module_manifest_fragments_into_the_apk",
            "hourly_builds_and_verifies_both_apks",
        ],
        "game" => &["hourly_builds_and_verifies_the_game_apk"],
        _ => panic!("unknown Android test target {target}"),
    };
    if target == "apk" {
        check_probe_groups();
    }
    let required = listed(&["--ignored"]);
    for probe in expected {
        assert!(
            required.contains(*probe),
            "{target} lost required probe {probe}"
        );
    }
    let check = command(&format!("android-tool-{target}"));
    check_selection(target, &check, &required).unwrap();
    let probe = expected[0];
    for filter in [
        format!("--skip {probe}"),
        "--skip=hourly_".to_owned(),
        "unrelated_filter".to_owned(),
        "--exact hourly_".to_owned(),
        "--list".to_owned(),
    ] {
        let filtered = format!("{check} {filter}");
        let error = check_selection(target, &filtered, &required).unwrap_err();
        assert!(error.contains(probe), "{filtered}: {error}");
    }
    check_selection(
        target,
        &format!("{check} --skip unrelated_filter"),
        &required,
    )
    .unwrap();

    // Exercise the zero exit that makes a missing opt-in easy to overlook. Only select
    // a probe the same binary just confirmed is ignored, so no SDK build can start here.
    let ordinary = check
        .replace("--include-ignored", "")
        .replace("--ignored", "");
    let error = check_selection(target, &ordinary, &required).unwrap_err();
    assert!(error.contains(probe), "{error}");
    let transcript = harness(&["--exact", probe, "--format", "pretty"]);
    assert!(
        transcript.contains(&format!("test {probe} ... ignored")),
        "{transcript}"
    );
    assert!(
        transcript.contains("0 passed; 0 failed; 1 ignored"),
        "{transcript}"
    );
    eprintln!("seed refused: android-skipped-probe :: Android probe skipped while check exited 0: {target} ignored {probe}");
}

fn check_jvm(shell: &str, jvm: &str) -> Result<(), String> {
    let (_, filters) = jvm.split_once(" -- ").ok_or("missing JVM selection")?;
    let filters: BTreeSet<_> = filters.split_ascii_whitespace().collect();
    let shell = shell.split_ascii_whitespace().collect::<Vec<_>>();
    let skipped = shell
        .windows(2)
        .filter(|pair| pair[0] == "--skip")
        .map(|pair| pair[1])
        .chain(shell.iter().filter_map(|word| word.strip_prefix("--skip=")));
    for name in skipped.chain(["jni", "jvm::"]) {
        if !filters.contains(name) || filters.iter().any(|arg| arg.starts_with('-')) {
            return Err(format!("missing scheduled Android shell probes {name}"));
        }
    }
    Ok(())
}

const NATIVE_FEATURES: &[&str] = &["ibex-carrier", "inline-text", "app-modules"];

fn check_native(check: &str) -> Result<(), String> {
    let (flags, features) = check
        .strip_prefix("env RUSTFLAGS='")
        .and_then(|text| text.split_once("' cargo test -p exact-android --features "))
        .ok_or("expected the Android hybrid test with RUSTFLAGS")?;
    if features.contains(char::is_whitespace) {
        return Err("expected the full Android hybrid suite without test filters".into());
    }
    for feature in NATIVE_FEATURES {
        if !features.split(',').any(|name| name == *feature) {
            return Err(format!("missing Android hybrid feature {feature}"));
        }
    }
    let flags = flags.split_ascii_whitespace().collect::<Vec<_>>();
    for &cfg in REQUIRED_NATIVE_CFGS {
        if !flags.windows(2).any(|pair| pair == ["--cfg", cfg]) {
            return Err(format!("missing Android hybrid configuration {cfg}"));
        }
    }
    Ok(())
}

fn check_probe_groups() {
    let mut silenced = toml::Table::new();
    silenced.insert("check".into(), command("android-tool-apk").into());
    silenced.insert("awaited".into(), "probe unavailable".into());
    assert_eq!(active_check(&silenced), None);
    for unit in REQUIRED_ANDROID_UNITS {
        command(unit);
    }
    let shell = command("android-shell");
    let jvm = command("android-shell-jvm");
    check_jvm(&shell, &jvm).unwrap();
    assert!(check_jvm(&shell, &jvm.replace("jvm::", ""))
        .unwrap_err()
        .contains("jvm::"));
    assert!(check_jvm(&shell, &format!("{jvm} --skip jni")).is_err());
    let native = command("android-hybrid-images");
    check_native(&native).unwrap();
    for &cfg in REQUIRED_NATIVE_CFGS {
        let stripped = native.replace(&format!("--cfg {cfg}"), "");
        assert!(check_native(&stripped).unwrap_err().contains(cfg));
    }
    for &feature in NATIVE_FEATURES {
        let stripped = native.replace(feature, "");
        assert!(check_native(&stripped).unwrap_err().contains(feature));
    }
    assert!(check_native(&format!("{native} -- --list")).is_err());
    let delivery = command("android-session-delivery");
    assert!(delivery
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| pair == ["--features", "delivery"]));
}
