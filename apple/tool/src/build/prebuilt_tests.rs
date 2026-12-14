use super::*;

#[test]
fn authored_inert_is_selected_from_the_compiled_prop() {
    for (body, selected) in [
        ("text \"inert=true\"", false),
        ("column inert=true\n      text \"Ready\"", true),
        ("column inert=false\n      text \"Ready\"", true),
        ("column inert=held\n      text \"Ready\"", true),
    ] {
        let plan = contract::compile(&format!(
            "component App\n  state held = false\n  view\n    {body}\n"
        ))
        .unwrap();
        assert_eq!(authored_inert(&plan), selected, "{body}");
    }
    for kind in [
        ResidentKind::Core,
        ResidentKind::Calls,
        ResidentKind::Canvas,
        ResidentKind::CanvasCalls,
    ] {
        let flags: Vec<_> = Recipe::new(kind).swift_defines().collect();
        assert_eq!(
            flags
                .windows(2)
                .any(|pair| pair == ["-D", "AUTHORED_INERT"]),
            !kind.draws(),
        );
    }
}

#[test]
fn app_specific_canvas_hosts_omit_the_shared_hidden_projection() {
    let caltrain = contract::compile_path(&root().join("apps/caltrain/app.contract")).unwrap();
    assert!(!crate::selection::accessibility_hidden(&caltrain));
    for (kind, expected) in [
        (ResidentKind::Core, true),
        (ResidentKind::Calls, true),
        (ResidentKind::Canvas, false),
        (ResidentKind::CanvasCalls, false),
    ] {
        let flags: Vec<_> = Recipe::new(kind).swift_defines().collect();
        assert_eq!(
            flags.windows(2).any(|pair| pair == ["-D", "ACCESSIBILITY_HIDDEN"]),
            expected,
            "Caltrain and other app-specific hosts decide hidden projection from the plan: {flags:?}",
        );
    }
}

#[test]
#[ignore = "reads the actual toolchain and SDK under selector aliases and changed compiler flags"]
fn prebuilt_key_uses_resolved_tools_and_compiler_flags() {
    let actual = key().unwrap();
    if let Ok(expected) = std::env::var("EXACT_PREBUILT_KEY_PROBE") {
        if std::env::var_os("EXACT_PREBUILT_CHANGED_FLAGS").is_some() {
            assert_ne!(
                actual, expected,
                "changed compiler flags serve the previous key"
            );
        } else {
            assert_eq!(
                actual, expected,
                "selector aliases rebuild the same resolved toolchain"
            );
        }
        return;
    }
    let sdk = sdk_tool("xcrun", &strings(&["--sdk", "macosx", "--show-sdk-path"])).unwrap();
    let developer = sdk_tool("xcode-select", &strings(&["-p"])).unwrap();
    let selected = sdk_tool("rustup", &strings(&["show", "active-toolchain"])).unwrap();
    for changed in [false, true] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "build::prebuilt::tests::prebuilt_key_uses_resolved_tools_and_compiler_flags",
                "--ignored",
            ])
            .env("EXACT_PREBUILT_KEY_PROBE", &actual)
            .env("SDKROOT", &sdk)
            .env("DEVELOPER_DIR", &developer)
            .env(
                "RUSTUP_TOOLCHAIN",
                selected.split_whitespace().next().unwrap(),
            );
        if changed {
            child
                .env("RUSTFLAGS", "--cfg exact_prebuilt_key_seed")
                .env("EXACT_PREBUILT_CHANGED_FLAGS", "1");
        }
        assert!(
            child.status().unwrap().success(),
            "key selector/flag seed escaped acceptance"
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "hashes the real toolchain, SDK and resolved package inputs"]
fn resident_key_tracks_layout_and_device_recipe_files() {
    let control = key().unwrap();
    for input in [
        "layout/api/src/lib.rs",
        "toolchain/device/release.toml",
        "toolchain/device/remap-rustc",
    ] {
        let changed = key_with(|path| {
            let mut bytes = fs::read(path)?;
            if path.ends_with(input) {
                bytes.push(b'\n');
            }
            Ok(bytes)
        })
        .unwrap();
        assert_ne!(
            control, changed,
            "{input} is missing from the resident host key"
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "traces the real SDK Swift compiler with separate row module caches"]
fn swift_tool_calls_use_the_rows_module_cache() {
    use std::{os::unix::fs::PermissionsExt, process::Command};

    if std::env::var_os("EXACT_TEST_SWIFT_CACHE_CHILD").is_some() {
        key().unwrap();
        return;
    }
    let out = root()
        .join("target")
        .join(format!("swift-cache-test-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let _cleanup = Building(out.clone());
    let xcrun = out.join("xcrun");
    fs::write(
        &xcrun,
        r#"#!/bin/sh
if [ "$3" = swiftc ]; then
 if [ -n "$EXACT_TEST_DROP_SWIFT_CACHE" ]; then
  set -- --sdk iphonesimulator swiftc --version
 fi
 printf '%s\n' "$@" > "$EXACT_TEST_SWIFT_TRACE"
fi
exec /usr/bin/xcrun "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&xcrun, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(out.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for (name, seed) in [("row-a", false), ("row-b", false), ("seed", true)] {
        let cache = out.join(name);
        let trace = cache.with_extension("args");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "build::prebuilt::tests::swift_tool_calls_use_the_rows_module_cache",
            ])
            .env("EXACT_TEST_SWIFT_CACHE_CHILD", "1")
            .env("EXACT_TEST_SWIFT_TRACE", &trace)
            .env("EXACT_TEST_DROP_SWIFT_CACHE", if seed { "1" } else { "" })
            .env("EXACT_HOURLY_SWIFT_CACHE", &cache)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let args = fs::read_to_string(&trace).unwrap();
        let args: Vec<_> = args.lines().collect();
        let expected = ["-module-cache-path", cache.to_str().unwrap()];
        assert_eq!(
            args.windows(2)
                .filter(|pair| pair[0] == "-module-cache-path")
                .collect::<Vec<_>>(),
            if seed {
                vec![]
            } else {
                vec![expected.as_slice()]
            },
            "{name}: SDK compiler invocations must receive only the row's module cache"
        );
    }
}

fn catalogue_read_law(seed: bool) -> std::result::Result<(), String> {
    use std::{cell::RefCell, time::Instant};
    let base = root().join(format!("target/build-record-reads-{}", std::process::id()));
    let _cleanup = Building(base.clone());
    fs::create_dir_all(&base).unwrap();
    let mut failures = vec![];
    for size in [8, 64] {
        let candidates = (0..size)
            .map(|index| format!("input{index}.rs"))
            .collect::<Vec<_>>();
        for file in &candidates {
            fs::write(base.join(file), file).unwrap();
        }
        let files = candidates
            .iter()
            .map(|file| format!("{file}\0"))
            .collect::<String>();
        for (phase, passes) in [("hit", 1), ("miss", 2)] {
            let started = Instant::now();
            let reads = RefCell::new(BTreeMap::<PathBuf, usize>::new());
            for _ in 0..passes + usize::from(seed) {
                hash_files(&mut Sha256::new(), &base, &files, |file| {
                    *reads.borrow_mut().entry(file.to_owned()).or_default() += 1;
                    fs::read(file)
                })
                .unwrap();
            }
            let reads = reads.into_inner();
            let total = reads.values().sum::<usize>();
            eprintln!(
                "catalogue {phase} at {size} inputs: {total} reads, {} μs",
                started.elapsed().as_micros()
            );
            if reads.len() != size || reads.values().any(|count| *count != passes) {
                failures.push(format!(
                    "{phase} at {size} inputs: {total} reads exceed or miss {}",
                    size * passes
                ));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn recording_rows_do_not_change_the_image_source_stamp() {
    let workspace = root();
    let files = run(
        "git",
        &strings(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            "apple/images",
        ]),
    )
    .unwrap();
    let stamp = |edit: Option<&Path>| {
        let mut hash = Sha256::new();
        hash_files(&mut hash, &workspace, &files, |file| {
            let mut bytes = fs::read(file)?;
            if edit == Some(file) {
                bytes.push(b'\n');
            }
            Ok(bytes)
        })
        .unwrap();
        hash.finalize()
    };
    let original = stamp(None);
    for row in ["apple/ledger.toml", "apple/ratchets.toml"] {
        let path = workspace.join(row);
        assert!(path.is_file(), "missing recording destination {row}");
        assert_eq!(stamp(Some(&path)), original, "{row} changes the stamp");
    }
    let source = workspace.join("apple/images/src/lib.rs");
    assert_ne!(stamp(Some(&source)), original, "image source is not hashed");
}

#[test]
fn build_record_reads_each_catalogue_input_once_per_identity_pass() {
    catalogue_read_law(false).unwrap();
    assert_eq!(
        catalogue_read_law(true).unwrap_err(),
        "hit at 8 inputs: 16 reads exceed or miss 8\nmiss at 8 inputs: 24 reads exceed or miss 16\nhit at 64 inputs: 128 reads exceed or miss 64\nmiss at 64 inputs: 192 reads exceed or miss 128"
    );
}

#[test]
fn resident_admission_names_both_refusals_with_source_positions() {
    let out = crate::root().join(format!("target/resident-admission-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let source = out.join("app.contract");
    fs::write(
        &source,
        concat!(
            "component App\n  view\n    column\n",
            "      text \"Text\" overflow-wrap=\"anywhere\"\n",
            "      canvas surface=missing(1) width=12 height=12\n"
        ),
    )
    .unwrap();
    let result = super::stamp("admission", &out.join("product"), &source);
    let Err(error) = result else {
        panic!("resident build accepted both refusals")
    };
    let check = |message: &str| {
        for finding in [
            ["overflow_wrap", "plan node 1", "app.contract:4:7"],
            ["missing", "plan node 2", "app.contract:5:7"],
        ] {
            assert!(
                message
                    .lines()
                    .any(|line| finding.iter().all(|part| line.contains(part))),
                "missing {finding:?} in {message}"
            );
        }
    };
    let error = error.to_string();
    check(&error);
    assert!(!out.join("product/Hello.app").exists());
    let seeded = error.lines().next().unwrap();
    assert!(std::panic::catch_unwind(|| check(seeded)).is_err());
    fs::remove_dir_all(out).unwrap();
}
#[test]
fn directory_copy_skips_symlinks_and_refuses_self_containment() {
    let base = std::env::temp_dir().join(format!("exact-copy-guard-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let app = base.join("app");
    fs::create_dir_all(app.join("assets/nested")).unwrap();
    fs::create_dir_all(app.join("node_modules")).unwrap();
    fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"ok\"\n",
    )
    .unwrap();
    fs::write(app.join("assets/nested/icon.png"), b"png").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("..", app.join("assets/loop")).unwrap();
        std::os::unix::fs::symlink("../..", app.join("node_modules/cycle")).unwrap();
    }

    let out = base.join("copied-app");
    resident::copy(&app, &out).unwrap();
    assert!(out.join("app.contract").is_file());
    assert_eq!(
        fs::read(out.join("assets/nested/icon.png")).unwrap(),
        b"png"
    );
    assert!(!out.join("assets/loop").exists());
    assert!(!out.join("node_modules/cycle").exists());

    let out_assets = base.join("copied-assets");
    images::copy_assets(&app.join("assets"), &out_assets).unwrap();
    assert_eq!(
        fs::read(out_assets.join("nested/icon.png")).unwrap(),
        b"png"
    );
    assert!(!out_assets.join("loop").exists());

    // Self-contained destinations outside `.exact` must be refused before creating files.
    assert!(resident::copy(&app, &app.join("out/source")).is_err());
    assert!(!app.join("out").exists());
    assert!(resident::copy(&app, &app).is_err());
    assert!(images::copy_assets(&app.join("assets"), &app.join("assets/sub")).is_err());
    assert!(images::copy_assets(&app.join("assets"), &app.join("assets/.exact/sub")).is_err());

    // Destinations under `<app>/.exact/` remain allowed because `.exact` is skipped during copy.
    let dev_out = app.join(".exact/dev-ios/run-1/gen-1/source");
    resident::copy(&app, &dev_out).unwrap();
    assert!(dev_out.join("app.contract").is_file());
    assert!(!dev_out.join(".exact").exists());
}

#[test]
fn hash_files_includes_compiled_transport_bridge_and_skips_ordinary_tests() {
    let base = std::env::temp_dir().join(format!("exact-prebuilt-bridge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let bridge = base.join("apple/transport/tests/bridge.rs");
    let ordinary = base.join("apple/transport/tests/other.rs");
    fs::create_dir_all(bridge.parent().unwrap()).unwrap();
    fs::write(&bridge, b"fn a() {}").unwrap();
    fs::write(&ordinary, b"fn test_a() {}").unwrap();
    let files = "apple/transport/tests/bridge.rs\0apple/transport/tests/other.rs\0";

    let digest_now = || {
        let mut h = Sha256::new();
        hash_files(&mut h, &base, files, |p| fs::read(p)).unwrap();
        format!("{:x}", h.finalize())
    };
    let initial = digest_now();

    fs::write(&ordinary, b"fn test_b() {}").unwrap();
    assert_eq!(digest_now(), initial, "ordinary test file must be excluded");

    fs::write(&bridge, b"fn b() {}").unwrap();
    assert_ne!(
        digest_now(),
        initial,
        "compiled apple/transport/tests/bridge.rs must change the host key"
    );
}

#[test]
fn prebuilt_build_inputs_key_profile_env_and_cargo_configs() {
    use std::ffi::OsString;
    let base = std::env::temp_dir().join(format!("exact-prebuilt-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let workspace = base.join("parent/worktree");
    let cargo_home = base.join("cargo-home");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&cargo_home).unwrap();

    let compute = |extra_env: &[(&str, &str)]| {
        let mut env = BTreeMap::<OsString, OsString>::new();
        for (k, v) in extra_env {
            env.insert(OsString::from(k), OsString::from(v));
        }
        let mut h = Sha256::new();
        hash_build_inputs(&mut h, &workspace, &env, Some(&cargo_home), |p| fs::read(p)).unwrap();
        format!("{:x}", h.finalize())
    };

    let baseline = compute(&[]);
    for (k, v) in [
        ("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true"),
        ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "0"),
        ("CARGO_TARGET_AARCH64_APPLE_IOS_SIM_LINKER", "/tmp/ld"),
        ("CC", "/tmp/cc"),
        ("CFLAGS", "-O0"),
        ("LDFLAGS", "-Wl,-dead_strip"),
        ("ICU4X_DATA_DIR", "/tmp/icu"),
    ] {
        assert_ne!(
            compute(&[(k, v)]),
            baseline,
            "changing {k} must change the resident host key"
        );
    }

    // Selector aliases and path-only Cargo vars must keep the same key.
    for (k, v) in [
        ("SDKROOT", "/Applications/Xcode.app/SDK"),
        (
            "DEVELOPER_DIR",
            "/Applications/Xcode.app/Contents/Developer",
        ),
        ("RUSTUP_TOOLCHAIN", "stable"),
        ("CARGO_TARGET_DIR", "/tmp/target"),
        ("CARGO_BUILD_JOBS", "8"),
    ] {
        assert_eq!(
            compute(&[(k, v)]),
            baseline,
            "{k} should not split the resident host key"
        );
    }

    // $CARGO_HOME/config.toml changes the key.
    fs::write(
        cargo_home.join("config.toml"),
        "[profile.release]\ndebug = true\n",
    )
    .unwrap();
    let with_home_cfg = compute(&[]);
    assert_ne!(with_home_cfg, baseline);

    // Ancestor .cargo/config.toml changes the key.
    let ancestor_cargo = base.join("parent/.cargo");
    fs::create_dir_all(&ancestor_cargo).unwrap();
    fs::write(
        ancestor_cargo.join("config.toml"),
        "[build]\nrustflags = []\n",
    )
    .unwrap();
    let with_ancestor_cfg = compute(&[]);
    assert_ne!(with_ancestor_cfg, with_home_cfg);
}

#[test]
fn a_single_usage_description_refusal_is_resident_admission() {
    let dir = crate::root().join(format!("target/resident-usage-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let _cleanup = Building(dir.clone());
    let source = dir.join("app.contract");
    fs::write(
        &source,
        include_str!("../../../../contract/cli/tests/fixtures/preflight/recorder.contract"),
    )
    .unwrap();
    let plan = contract::compile_path(&source).unwrap();
    let packages: Vec<_> = plan.package_extensions().into_values().collect();
    fs::write(
        dir.join("app.json"),
        serde_json::json!({
            "app": {"id": "test.record", "name": "Record"},
            "packages": packages,
            "grants": ["media.microphone"],
        })
        .to_string(),
    )
    .unwrap();
    let product = dir.join("product");
    let result = super::stamp("usage", &product, &source);
    let Err(Failure::Admission(checks)) = result else {
        panic!(
            "expected resident admission refusal, got {:?}",
            result.err()
        );
    };
    assert_eq!(checks.len(), 1);
    let error = Failure::Admission(checks).to_string();
    assert!(
        error.contains("manifest-usage-description-missing")
            && error.contains("NSMicrophoneUsageDescription"),
        "{error}"
    );
    assert!(!product.exists());
}

#[cfg(unix)]
include!("prebuilt_local_tests.rs");

#[cfg(unix)]
#[path = "device_inputs_tests.rs"]
mod device_inputs;
