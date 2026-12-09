use exact_apple_tool::{
    build::{self, Options},
    root, run,
    simulator::{simctl, Simulator},
    strings, Result,
};
use std::{fs, path::Path, process::Command};

#[test]
#[ignore = "dispatches touch input in release, development and a UIKit collection on a simulator"]
fn a_drag_on_a_pressable_tile_scrolls_without_opening_its_detail() -> Result<()> {
    build::prebuild(true)?;
    let out = build::product_directory(&format!("scroll-press-xctest-{}", std::process::id()));
    prepare(&out)?;
    if let Ok(id) = std::env::var("EXACT_TEST_BOOTED_SIMULATOR") {
        return exercise(&out, &id);
    }
    let mut device =
        Simulator::named_for_automation(&format!("scroll-press-{}", std::process::id()))?;
    let result = exercise(&out, &device.id);
    let deleted = device.delete();
    result.and(deleted)
}

fn prepare(out: &Path) -> Result<()> {
    let tests = root().join("apple/tool/tests");
    let project = out.join("Observe.xcodeproj");
    let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
    let collection = out.join("Collection.app");
    fs::create_dir_all(project.join(scheme).parent().unwrap()).map_err(|e| e.to_string())?;
    fs::create_dir_all(&collection).map_err(|e| e.to_string())?;
    for file in ["project.pbxproj", scheme] {
        fs::copy(
            tests.join("dialog_access/Observe.xcodeproj").join(file),
            project.join(file),
        )
        .map_err(|e| e.to_string())?;
    }
    let fixture = tests.join("list/flick");
    for file in ["app.contract", "Observe.swift"] {
        fs::copy(fixture.join(file), out.join(file)).map_err(|e| e.to_string())?;
    }
    fs::write(
        out.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .map_err(|e| e.to_string())?;
    fs::copy(fixture.join("Info.plist"), collection.join("Info.plist"))
        .map_err(|e| e.to_string())?;
    let sdk = run(
        "xcrun",
        &strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;
    run(
        "xcrun",
        &strings(&[
            "--sdk",
            "iphonesimulator",
            "swiftc",
            "-target",
            "arm64-apple-ios18.0-simulator",
            "-sdk",
            sdk.trim(),
            "-parse-as-library",
            fixture.join("Collection.swift").to_str().unwrap(),
            "-o",
            collection.join("Collection").to_str().unwrap(),
        ]),
    )?;
    Ok(())
}

fn exercise(out: &Path, id: &str) -> Result<()> {
    simctl(&["install", id, out.join("Collection.app").to_str().unwrap()])?;
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "scroll-press",
            &out.join("app.contract"),
        )?;
        assert!(product.identifier.contains("scroll-press"));
        simctl(&["install", id, product.bundle.to_str().unwrap()])?;
    }

    let log = out.join("xctest.log");
    let output = fs::File::create(&log).map_err(|e| e.to_string())?;
    let status = Command::new("xcodebuild")
        .args([
            "-project",
            out.join("Observe.xcodeproj").to_str().unwrap(),
            "-scheme",
            "Observe",
            "-derivedDataPath",
            out.join("build").to_str().unwrap(),
            "-destination",
            &format!("id={id}"),
            "-jobs",
            "8",
            "-parallel-testing-enabled",
            "NO",
            "-test-timeouts-enabled",
            "NO",
            "ARCHS=arm64",
            "CODE_SIGNING_ALLOWED=NO",
            "test",
        ])
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(output)
        .status()
        .map_err(|e| e.to_string())?;
    let report = fs::read_to_string(&log).map_err(|e| e.to_string())?;
    for line in report.lines().filter(|line| {
        line.starts_with("Flick ")
            || line.starts_with("Test Case ")
            || line.contains("failed:")
            || line.contains("Executed ")
    }) {
        eprintln!("{line}");
    }
    if report.lines().any(|line| {
        (line.starts_with("Test Case ") && line.contains(" skipped"))
            || (line.trim_start().starts_with("Executed ")
                && line
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .windows(2)
                    .any(|pair| {
                        pair[1].starts_with("skipped") && pair[0].trim_end_matches(',') != "0"
                    }))
    }) {
        return Err(format!("XCTest skipped a drag case; see {}", log.display()).into());
    }
    if !status.success() {
        return Err(format!(
            "scroll and press XCTest exited {status}; see {}",
            log.display()
        )
        .into());
    }
    let passed = report
        .lines()
        .filter(|line| line.starts_with("Test Case ") && line.contains(" passed ("))
        .count();
    assert_eq!(
        passed,
        9,
        "XCTest must pass all nine cases; see {}",
        log.display()
    );
    check_flick_cadence(&report)?;
    Ok(())
}

fn check_flick_cadence(report: &str) -> Result<()> {
    // Touch-down falls between the start of synthesis and the next idle wait.
    // Bound its time from both sides without assuming the driver dispatches inline.
    let lines = report
        .lines()
        .skip_while(|line| !line.contains("testFlicksRelease]' started"))
        .skip(1)
        .take_while(|line| !line.starts_with("Test Case "));
    let mut contacts = Vec::new();
    let mut start = None;
    for line in lines {
        let time = || {
            line.split_whitespace()
                .nth(2)
                .and_then(|seconds| seconds.strip_suffix('s'))
                .and_then(|seconds| seconds.parse::<f64>().ok())
                .ok_or_else(|| format!("XCTest did not time flick synthesis: {line}"))
        };
        if line.ends_with("Synthesize event") {
            assert!(
                start.replace(time()?).is_none(),
                "flick synthesis did not end"
            );
        } else if line.contains("Wait for ") && line.ends_with(" to idle") {
            if let Some(before) = start.take() {
                let after = time()?;
                assert!(before <= after, "flick synthesis ended before it started");
                contacts.push((before, after));
            }
        }
    }
    assert!(start.is_none(), "the final flick synthesis did not end");
    assert_eq!(contacts.len(), 10, "XCTest must time every flick");
    // XCTest prints centiseconds, so allow for rounding at both ends.
    let intervals: Vec<_> = contacts
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].1 - 0.01, pair[1].1 - pair[0].0 + 0.01))
        .collect();
    eprintln!("Flick release touch-down bounds (seconds): {intervals:.2?}");
    assert!(
        intervals.iter().all(|&(min, max)| min >= 3.5 && max <= 6.0),
        "every flick touch-down must be 3.5 to 6 seconds after the previous one"
    );
    Ok(())
}
