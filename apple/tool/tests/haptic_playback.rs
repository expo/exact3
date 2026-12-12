#![cfg(target_os = "macos")]

use std::process::Command;

#[test]
fn seeded_pattern_playback_recovers_without_replaying_retired_cues() {
    let apple = exact_apple_tool::root().join("apple");
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("Playback");
    let built = Command::new("xcrun")
        .args(["swiftc", "-parse-as-library", "-warnings-as-errors"])
        .arg(apple.join("haptics/PatternPlayback.swift"))
        .arg(apple.join("tool/tests/haptics/Playback.swift"))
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
