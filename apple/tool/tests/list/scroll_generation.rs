use exact_apple_tool::{
    build::{self, Options},
    root, run,
    simulator::Simulator,
    strings, Result,
};
use std::{fs, time::Instant};

#[test]
#[ignore = "requires the selected simulator archive and drives the UIKit list through XCTest"]
fn dialog_product_list_reaches_its_end_in_uikit() -> Result<()> {
    let tests = root().join("apple/tool/tests");
    let fixture = tests.join("list");
    let scratch = root()
        .join("target/list-dialog-xctest")
        .join(std::process::id().to_string());
    let project = scratch.join("Observe.xcodeproj");
    let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
    fs::create_dir_all(project.join(scheme).parent().unwrap()).map_err(|e| e.to_string())?;
    let template = tests.join("dialog_access/Observe.xcodeproj");
    for file in ["project.pbxproj", scheme] {
        fs::copy(template.join(file), project.join(file)).map_err(|e| e.to_string())?;
    }
    fs::copy(
        fixture.join("ScrollGeneration.swift"),
        scratch.join("Observe.swift"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        scratch.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .map_err(|e| e.to_string())?;
    let source = scratch.join("app.contract");
    fs::copy(
        root().join("apple/inputs/scroll_generation.contract"),
        &source,
    )
    .map_err(|e| e.to_string())?;
    let mut products = Vec::new();
    for development in [true, false] {
        products.push(build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "list-dialog-scroll",
            &source,
        )?);
    }
    let started = Instant::now();
    eprintln!("{}", run("uptime", &[])?);
    let mut device =
        Simulator::named_for_automation(&format!("list-dialog-scroll-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for product in &products {
            device.install(product)?;
        }
        let destination = format!("id={}", device.id);
        let derived = scratch.join("build");
        let command = strings(&[
            "-project",
            project
                .to_str()
                .ok_or("XCTest project path must be UTF-8")?,
            "-scheme",
            "Observe",
            "-derivedDataPath",
            derived
                .to_str()
                .ok_or("XCTest products path must be UTF-8")?,
            "-destination",
            &destination,
            "-jobs",
            "8",
            "-parallel-testing-enabled",
            "NO",
            "ARCHS=arm64",
            "CODE_SIGNING_ALLOWED=NO",
            "test",
        ]);
        let report = run("xcodebuild", &command)?;
        for line in report
            .lines()
            .filter(|line| line.contains("Test Case") || line.contains("Executed "))
        {
            eprintln!("{line}");
        }
        Ok(())
    })();
    let deleted = device.delete();
    eprintln!("UIKit dialog scroll: {:.2?}", started.elapsed());
    eprintln!("{}", run("uptime", &[])?);
    result?;
    deleted
}
