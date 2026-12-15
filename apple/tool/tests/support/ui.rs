use exact_apple_tool::{build, root, simulator::Simulator, Result};
use std::fs;

pub(super) fn run_xctest(device: &Simulator, test: &str, source: &str) -> Result<()> {
    use exact_apple_tool::{run, strings};
    let out = build::product_directory("ui-tests").join(test);
    let project = out.join("Observe.xcodeproj");
    let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
    let reference = root().join("apple/tool/tests/dialog_access/Observe.xcodeproj");
    fs::create_dir_all(project.join(scheme).parent().unwrap()).map_err(|e| e.to_string())?;
    for path in ["project.pbxproj", scheme] {
        fs::copy(reference.join(path), project.join(path)).map_err(|e| e.to_string())?;
    }
    fs::write(out.join("Observe.swift"), source).map_err(|e| e.to_string())?;
    let derived = out.join("build");
    let common = strings(&[
        "-project",
        project.to_str().unwrap(),
        "-scheme",
        "Observe",
        "-derivedDataPath",
        derived.to_str().unwrap(),
        "-jobs",
        "6",
        "-parallel-testing-enabled",
        "NO",
        "ARCHS=arm64",
        "CODE_SIGNING_ALLOWED=NO",
        "-destination",
        &format!("id={}", device.id),
    ]);
    run(
        "xcodebuild",
        &[common.clone(), strings(&["-quiet", "build-for-testing"])].concat(),
    )?;
    let mut args = [common, strings(&["test-without-building"])].concat();
    args.push(format!("-only-testing:Observe/Observe/{test}"));
    let output = run("xcodebuild", &args)?;
    if !output
        .lines()
        .any(|line| line.contains(test) && line.contains("passed"))
    {
        return Err(format!("XCTest did not report a pass for {test}").into());
    }
    for line in output.lines().filter(|line| line.contains("UIKIT FIELD ")) {
        eprintln!("{line}");
    }
    Ok(())
}
