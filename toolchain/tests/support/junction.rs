//! A directory junction exercises reparse-point handling under a standard user account.
use std::{path::Path, process::Command};

pub fn create(parent: &Path, target: &str) {
    let result = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/j", "link", target])
        .current_dir(parent)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}
