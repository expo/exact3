#![cfg(target_os = "macos")]

use std::process::Command;

#[test]
fn seeded_pattern_playback_recovers_without_replaying_retired_cues() {
    run_probe("PatternPlayback", "Playback", &[]);
}

#[test]
fn feedback_follows_its_active_scene_and_window() {
    // Foundation supplies real notifications. The probe controls the UIKit boundaries.
    run_probe(
        "HapticFeedback",
        "Scenes",
        &["-module-alias", "UIKit=Foundation"],
    );
}

fn run_probe(source: &str, probe: &str, flags: &[&str]) {
    let apple = exact_apple_tool::root().join("apple");
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join(probe);
    let built = Command::new("xcrun")
        .args(["swiftc", "-parse-as-library", "-warnings-as-errors"])
        .args(flags)
        .arg(apple.join(format!("haptics/{source}.swift")))
        .arg(apple.join(format!("tool/tests/haptics/{probe}.swift")))
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let run = Command::new(bin).output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
