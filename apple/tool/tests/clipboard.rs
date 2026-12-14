#![cfg(target_os = "macos")]

#[path = "navigation_forms/observer.rs"]
mod observer;

use exact_apple_tool::{
    build,
    simulator::{simctl, Simulator},
    Result,
};
use std::fs;

#[test]
#[ignore = "builds a UIKit product and taps its control on a fresh simulator"]
fn a_contract_control_writes_the_last_committed_text() -> Result<()> {
    let fixture = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = fixture.path();
    let source = dir.join("app.contract");
    fs::write(
        dir.join("app.json"),
        r#"{"app":{"id":"org.example.copy","name":"Copy"},"grants":["clipboard.write"]}"#,
    )
    .map_err(|e| e.to_string())?;
    fs::write(&source, "component App:\n  state message = \"Copied from the diary\"\n  action copy:\n    copyText(\"First write\")\n    copyText(message)\n  view:\n    button \"Copy entry\" press=copy testId=\"copy-entry\"\n").map_err(|e| e.to_string())?;
    let product = build::build_app_from(
        build::Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "clipboard-control",
        &source,
    )?;
    let device = Simulator::fresh_named("clipboard-control")?;
    observer::install(&device.id, &product.bundle)?;
    let test = r#"
import XCTest

final class ClipboardTests: XCTestCase {
  func testCopy() {
    let app = XCUIApplication(bundleIdentifier: "BUNDLE_ID")
    app.launch()
    let button = app.buttons["copy-entry"]
    XCTAssertTrue(button.waitForExistence(timeout: 10), app.debugDescription)
    button.tap()
  }
}
"#
    .replace("BUNDLE_ID", &product.identifier);
    observer::observe(&device.id, dir, &test, "ClipboardTests")?;
    assert_eq!(simctl(&["pbpaste", &device.id])?, "Copied from the diary");
    Ok(())
}
