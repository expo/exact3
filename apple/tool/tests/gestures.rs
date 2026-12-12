use exact_apple_tool::{
    build::{self, Options},
    root, run,
    simulator::Simulator,
    strings, Result,
};
use std::{fs, time::Instant};

#[test]
#[ignore = "builds apps/apple-gestures on iOS Simulator and drives swipe/detent commits and two-way sync through XCTest"]
fn apple_gestures_commit_and_two_way_sync_in_uikit() -> Result<()> {
    let tests = root().join("apple/tool/tests");
    let fixture = tests.join("gestures");
    let scratch = root()
        .join("target/apple-gestures-xctest")
        .join(std::process::id().to_string());
    let project = scratch.join("Observe.xcodeproj");
    let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
    fs::create_dir_all(project.join(scheme).parent().unwrap()).map_err(|e| e.to_string())?;
    let template = tests.join("dialog_access/Observe.xcodeproj");
    for file in ["project.pbxproj", scheme] {
        fs::copy(template.join(file), project.join(file)).map_err(|e| e.to_string())?;
    }
    fs::copy(fixture.join("Observe.swift"), scratch.join("Observe.swift"))
        .map_err(|e| e.to_string())?;

    let app_dir = root().join("apps/apple-gestures");
    let source = app_dir.join("app.contract");
    let mut products = Vec::new();
    for development in [true, false] {
        products.push(build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "apple-gestures",
            &source,
        )?);
    }

    let started = Instant::now();
    let mut device =
        Simulator::named_for_automation(&format!("apple-gestures-{}", std::process::id()))?;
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
    let _ = fs::remove_dir_all(&scratch);
    eprintln!("UIKit gestures XCTest: {:.2?}", started.elapsed());
    result?;
    deleted
}

#[test]
#[ignore = "builds an iOS Simulator app combining <image> and reorderFor and verifies launch succeeds without snapshot ABI crash"]
fn apple_images_with_reorder_launches_without_snapshot_abi_crash() -> Result<()> {
    let scratch = root()
        .join("target/apple-images-reorder-sim")
        .join(std::process::id().to_string());
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let source = scratch.join("app.contract");
    fs::write(
        scratch.join("app.json"),
        r#"{ "app": { "name": "ImagesReorder", "id": "com.exact.images-reorder" } }"#,
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        &source,
        r#"component App
  state items = ["Alpha", "Beta", "Gamma"]
  state drops = 0
  action onDrop(item: string, before: option<string>)
    drops = drops + 1
  view
    column padding=16 gap=12 width="100%" height="100%"
      image "symbol:star" width=24 height=24
      text `Drops: ${drops}` testId="status"
      list id="tasks" testId="tasks" virtualized=true reorderdrop=onDrop estimated-item-height=44 height=200 width="100%"
        for item in items key=item
          row height=44 align-items="center" gap=8 testId=`row-${item}`
            column reorderFor="tasks" testId=`grip-${item}` touch-action="none" width=32 height=32
              text "::"
            text `${item}`
"#,
    )
    .map_err(|e| e.to_string())?;

    let product = build::build_app_from(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-images-reorder",
        &source,
    )?;
    let out_dir = product
        .bundle
        .parent()
        .ok_or("built bundle has no output directory")?;
    let links_swift = fs::read_to_string(out_dir.join("Links.swift")).map_err(|e| e.to_string())?;
    assert!(
        links_swift.contains(
            "let exact_gesture_reorder_sync_snapshot = exact_images_gesture_reorder_sync_snapshot"
        ),
        "expected companion reorder sync alias in Links.swift"
    );
    let symbols = fs::read_to_string(out_dir.join("symbols.txt")).map_err(|e| e.to_string())?;
    assert!(
        symbols.contains("_exact_images_gesture_reorder_sync_snapshot"),
        "expected _exact_images_gesture_reorder_sync_snapshot in linked symbols"
    );

    let mut device = Simulator::named(&format!("images-reorder-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let (tree, pid) = device.launch(&product, "images-reorder-tree.json", &[])?;
        let _ = device.stop(pid);
        let session = &tree["sessions"][0];
        let nodes = session["nodes"]
            .as_array()
            .ok_or("expected sessions[0].nodes array")?;
        assert!(
            nodes
                .iter()
                .any(|node| node["text"].as_str() == Some("Drops: 0")),
            "expected mounted status text in tree: {session}"
        );
        assert!(
            nodes
                .iter()
                .any(|node| node["text"].as_str() == Some("Alpha")),
            "expected mounted reorder row text in tree: {session}"
        );
        Ok(())
    })();
    let deleted = device.delete();
    let _ = fs::remove_dir_all(&scratch);
    result?;
    deleted
}
