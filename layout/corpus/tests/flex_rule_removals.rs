use std::{path::Path, process::Command};

#[test]
#[ignore = "builds each solver removal in a private workspace"]
fn stored_controls_refuse_rule_removals() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/flex-seeds/check.py");
    assert!(Command::new("python3")
        .arg(script)
        .status()
        .unwrap()
        .success());
}
