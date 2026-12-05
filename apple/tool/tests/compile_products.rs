use exact_apple_tool::{build, Result};

#[test]
fn caltrain_release_names_the_missing_app_source_carrier() {
    use std::{env, fs, path::PathBuf, process::Command};

    let Some(out) = env::var_os("EXACT_CALTRAIN_RELEASE_GUARD").map(PathBuf::from) else {
        let out = exact_apple_tool::root()
            .join("target")
            .join(format!("caltrain-release-guard-{}", std::process::id()));
        assert!(!out.exists(), "staging directory already exists");
        let child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "--nocapture",
                "caltrain_release_names_the_missing_app_source_carrier",
            ])
            .env("EXACT_CALTRAIN_RELEASE_GUARD", &out)
            .env("EXACT_HOURLY_PRODUCTS", &out)
            .env_remove("EXACT_HOURLY_SHARED_PRODUCTS")
            .output()
            .unwrap();
        if out.exists() {
            fs::remove_dir_all(out).unwrap();
        }
        assert!(
            child.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    };

    let options = build::Options {
        simulator: false,
        development: false,
        reference: false,
    };
    let compile_out = out.join("compile-only/device-caltrain-release");
    let product_out = out.join("device-caltrain-release");
    let release_diagnostic = |names: &str| {
        format!("iOS release cannot answer app-source calls from {names}. Build a plan without app sources until a device carrier is available.")
    };
    let check = |refusal: &str| -> std::result::Result<(), String> {
        let names = refusal
            .strip_prefix("iOS release cannot answer app-source calls from ")
            .and_then(|line| {
                line.strip_suffix(
                    ". Build a plan without app sources until a device carrier is available.",
                )
            })
            .ok_or_else(|| format!("unexpected release diagnostic: {refusal}"))?;
        let mut names: Vec<_> = names.split(", ").collect();
        names.sort_unstable();
        if names
            != [
                "board",
                "defaultLocation",
                "nearest",
                "search",
                "station",
                "stations",
            ]
        {
            return Err(format!("wrong app sources: {names:?}"));
        }
        if compile_out.exists() || product_out.exists() {
            return Err("the release refusal leaves a product directory".into());
        }
        Ok(())
    };
    check(
        &build::compile_app(options, "caltrain")
            .unwrap_err()
            .to_string(),
    )
    .unwrap();
    check(
        &build::build_app(options, "caltrain")
            .unwrap_err()
            .to_string(),
    )
    .unwrap();
    assert_eq!(
        check(&release_diagnostic("defaultLocation")).unwrap_err(),
        r#"wrong app sources: ["defaultLocation"]"#
    );
    fs::create_dir_all(&product_out).unwrap();
    assert_eq!(
        check(&release_diagnostic(
            "board, defaultLocation, nearest, search, station, stations"
        ))
        .unwrap_err(),
        "the release refusal leaves a product directory"
    );
}

macro_rules! product {
    ($app:literal, $reference:literal, $device_release:ident, $device_development:ident,
     $simulator_release:ident, $simulator_development:ident) => {
        product!(@case $device_release, $app, $reference, false, false);
        product!(@case $device_development, $app, $reference, false, true);
        product!(@case $simulator_release, $app, $reference, true, false);
        product!(@case $simulator_development, $app, $reference, true, true);
    };
    (@case $name:ident, $app:literal, $reference:literal, $simulator:literal, $development:literal) => {
        #[test]
        #[ignore = "compiles an iOS product with the Xcode SDK"]
        fn $name() -> Result<()> {
            build::compile_app(
                build::Options {
                    simulator: $simulator,
                    development: $development,
                    reference: $reference,
                },
                $app,
            )
        }
    };
}

product!(
    "hello",
    false,
    hello_device_release,
    hello_device_development,
    hello_simulator_release,
    hello_simulator_development
);
product!(@case notes_device_release, "notes", false, false, false);
product!(@case notes_simulator_release, "notes", false, true, false);
product!(@case notes_simulator_development, "notes", false, true, true);

#[test]
#[ignore = "compiles Notes with the device SDK and exercises the geometry seed"]
fn notes_device_development() -> Result<()> {
    build::compile_app(
        build::Options {
            simulator: false,
            development: true,
            reference: false,
        },
        "notes",
    )?;
    #[cfg(target_os = "macos")]
    if std::env::var_os("EXACT_NOTES_OBSERVATION_SEED").is_none() {
        notes_device_development_refuses_simulator_only_observation();
    }
    Ok(())
}

product!(
    "hello",
    true,
    reference_device_release,
    reference_device_development,
    reference_simulator_release,
    reference_simulator_development
);

macro_rules! fixture {
    ($module:ident, $app:literal) => {
        mod $module {
            use super::*;
            product!(
                $app,
                false,
                device_release,
                device_development,
                simulator_release,
                simulator_development
            );
        }
    };
}

fixture!(apple_alerts, "apple-alerts");
fixture!(apple_appearance, "apple-appearance");
fixture!(apple_fields, "apple-fields");
fixture!(apple_images, "apple-images");
fixture!(apple_list, "apple-list");
fixture!(apple_navigation, "apple-navigation");
fixture!(apple_tabs, "apple-tabs");
fixture!(apple_text, "apple-text");
fixture!(apple_vectors, "apple-vectors");
fixture!(product_tabs, "product-tabs");

#[cfg(target_os = "macos")]
#[test]
#[ignore = "type-checks the Caltrain simulator development archive"]
fn caltrain_development_typechecks_both_input_sources() -> Result<()> {
    let compiler = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| exact_apple_tool::root().join("target/skelios"))
        .join("rust-caltrain-typecheck");
    build::typecheck_caltrain_canvas_inputs(&compiler)
}

#[cfg(target_os = "macos")]
fn notes_device_development_refuses_simulator_only_observation() {
    use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

    let products = env::var_os("EXACT_HOURLY_PRODUCTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| exact_apple_tool::root().join("target/skelios"));
    let tools = products.join(format!("observation-seed-{}", std::process::id()));
    fs::create_dir_all(&tools).unwrap();
    let xcrun = tools.join("xcrun");
    fs::write(
        &xcrun,
        r#"#!/bin/bash
if [[ "$3" != swiftc ]]; then exec /usr/bin/xcrun "$@"; fi
count=0
args=()
for arg; do
    case "$arg" in
        */apple/swift/Observation.swift) ((count+=1));;
        *) args+=("$arg");;
    esac
done
if [[ "$count" != 1 ]]; then echo "expected one Observation.swift argument, got $count" >&2; exit 2; fi
exec /usr/bin/xcrun "${args[@]}"
"#,
    )
    .unwrap();
    fs::set_permissions(&xcrun, fs::Permissions::from_mode(0o755)).unwrap();
    let path = env::var_os("PATH").unwrap();
    let path =
        env::join_paths(std::iter::once(tools.clone()).chain(env::split_paths(&path))).unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "notes_device_development",
        ])
        .env("PATH", path)
        .env("EXACT_NOTES_OBSERVATION_SEED", "1")
        .env("EXACT_HOURLY_PRODUCTS", tools.join("products"))
        .env_remove("EXACT_HOURLY_SHARED_PRODUCTS")
        .output()
        .unwrap();
    fs::remove_dir_all(tools).unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    let diagnostic = stderr.lines().find(|line| {
        line.contains("Comparison.swift") && line.contains("cannot find 'rect' in scope")
    });
    assert!(
        !result.status.success() && diagnostic.is_some(),
        "{stdout}\n{stderr}"
    );
    println!(
        "Omitted Observation.swift seed refused by Comparison.swift: cannot find 'rect' in scope"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "compiles and links the Canvas simulator archive without app calls"]
fn canvas_resident_simulator_without_app_calls_links_its_clock() -> Result<()> {
    use std::fs;
    let root = exact_apple_tool::root();
    let target = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let out = target
        .join("compile-only/canvas-clock")
        .join(std::process::id().to_string());
    let fixture = root.join("apple/tool/tests/canvas/resident");
    let staged = out.join("source");
    fs::create_dir_all(&staged).map_err(|error| error.to_string())?;
    // Keep the data manifest's path dependencies relative to the fixture.
    std::os::unix::fs::symlink(fixture.join("data"), staged.join("data"))
        .map_err(|error| error.to_string())?;
    for file in ["app.contract", "app.json"] {
        fs::copy(fixture.join(file), staged.join(file)).map_err(|error| error.to_string())?;
    }
    let (plan, _) = contract::compile_path_mapped(&staged.join("app.contract"))
        .map_err(|error| format!("{error:?}"))?;
    assert!(
        exact_engine_interim::Interim::app_sources(&plan.encode())?.is_empty(),
        "the fixture must select the Canvas archive without app calls"
    );
    let result = build::build_resident_from(
        "canvas-clock",
        &out.join("product"),
        &staged.join("app.contract"),
    )
    .map(|product| assert!(product.executable.is_file(), "Canvas resident did not link"));
    fs::remove_dir_all(&out).map_err(|error| error.to_string())?;
    result
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "links a standalone Canvas plan with a clock and a key receiver"]
fn canvas_standalone_simulator_links_its_clock_and_key_reader() -> Result<()> {
    use std::fs;
    let root = exact_apple_tool::root();
    let out = build::product_directory("compile-only")
        .join("canvas-clock-reader")
        .join(std::process::id().to_string());
    let staged = out.join("source");
    let private_target = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET");
    if let Some(target) = &private_target {
        assert!(
            !staged.starts_with(target),
            "exercise an app outside the compiler directory"
        );
    }
    let source = staged.join("app.contract");
    let fixture = root.join("apple/tool/tests/canvas/resident");
    fs::create_dir_all(&staged).map_err(|error| error.to_string())?;
    // Keep the data crate's relative dependencies rooted at the fixture.
    std::os::unix::fs::symlink(fixture.join("data"), staged.join("data"))
        .map_err(|error| error.to_string())?;
    fs::copy(fixture.join("app.json"), staged.join("app.json"))
        .map_err(|error| error.to_string())?;
    fs::write(
        &source,
        r##"component App
  state presses = 0
  state ticked = false
  action readKey(key: string)
    presses = presses + 1
  action tick
    ticked = true
  task timer when not ticked
    after(300, tick)
  view
    column
      input keydown=readKey aria-label="Keyboard" width=160 height=32
      canvas surface=rectangle(36, "#d02020") width=160 height=32
"##,
    )
    .map_err(|error| error.to_string())?;
    let result = build::build_app_from(
        build::Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "canvas-clock-reader",
        &source,
    )
    .map(|product| {
        assert!(product.executable.is_file());
        if private_target.is_some() {
            assert!(
                !staged.join(".exact/drawing").exists(),
                "the worker wrote into the app"
            );
        }
    });
    fs::remove_dir_all(&out).map_err(|error| error.to_string())?;
    result
}
