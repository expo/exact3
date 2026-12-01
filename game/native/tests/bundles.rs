//! A game's shader bundle beside its executable, as the examples read it: a
//! file that is not there is no bundle, and one that is there and cannot be read
//! is an error that names the path and the cause, never an absence. Each
//! `seeded_` test is a failure the check refuses.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "../examples/support/bundle.rs"]
mod beside;
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

type Check = Result<(), String>;
#[cfg(target_os = "linux")]
const EXAMPLES: [(&str, &str); 2] = [
    ("drift-vulkan", "drift.shaders"),
    ("wharf-vulkan", "wharf.shaders"),
];
#[cfg(target_os = "macos")]
const EXAMPLES: [(&str, &str); 2] = [
    ("drift-metal", "drift.shaders"),
    ("wharf-metal", "wharf.shaders"),
];

type Read = fn(&Path) -> Result<Option<Vec<u8>>, String>;

/// A directory of this test's own, with `name` in it made by `make`.
fn placed(name: &str, make: impl FnOnce(&Path)) -> PathBuf {
    let path = common::scratch(name);
    make(&path);
    path
}

/// A file no one may read. False where this user reads it anyway.
fn unreadable(path: &Path) -> bool {
    std::fs::write(path, b"bundle").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::read(path).is_err()
}

/// What `read` makes of a bundle that is absent, readable, and present but
/// unreadable (a directory in its place, and a file without permission).
fn reads(read: Read) -> Check {
    let absent = placed("wharf.shaders", |_| {});
    match read(&absent) {
        Ok(None) => {}
        other => return Err(format!("no file was {other:?}")),
    }
    let whole = placed("wharf.shaders", |path| {
        std::fs::write(path, b"bundle").unwrap()
    });
    match read(&whole) {
        Ok(Some(bytes)) if bytes == b"bundle" => {}
        other => return Err(format!("a readable file was {other:?}")),
    }
    let directory = placed("wharf.shaders", |path| std::fs::create_dir(path).unwrap());
    let mut kept = true;
    let closed = placed("wharf.shaders", |path| kept = unreadable(path));
    for path in [Some(directory), kept.then_some(closed)]
        .into_iter()
        .flatten()
    {
        match read(&path) {
            Err(refusal) if refusal.contains(&path.display().to_string()) => {
                let cause = std::fs::read(&path).unwrap_err().to_string();
                if !refusal.contains(&cause) {
                    return Err(format!("the refusal names no cause ({cause}): {refusal}"));
                }
            }
            other => return Err(format!("an unreadable bundle was {other:?}")),
        }
    }
    Ok(())
}

#[test]
fn a_bundle_that_is_present_and_unreadable_is_an_error_with_its_path_and_cause() {
    reads(beside::read).unwrap();
}

#[test]
fn seeded_an_unreadable_bundle_read_as_absent_is_refused() {
    let refusal = reads(|path| Ok(std::fs::read(path).ok())).unwrap_err();
    assert!(
        refusal.contains("an unreadable bundle was Ok(None)"),
        "{refusal}"
    );
}

#[test]
fn seeded_an_absent_bundle_read_as_an_error_is_refused() {
    let strict: Read = |path| std::fs::read(path).map(Some).map_err(|e| e.to_string());
    let refusal = reads(strict).unwrap_err();
    assert!(refusal.contains("no file was Err"), "{refusal}");
}

/// `example` copied to a directory of its own with `beside` made in it, run
/// held for one tick, which makes no device.
fn started(example: &str, bundle: &str, make: impl FnOnce(&Path)) -> (bool, String, PathBuf) {
    let copy = common::scratch(example);
    std::fs::copy(common::example(example), &copy).unwrap();
    let path = copy.with_file_name(bundle);
    make(&path);
    let out = std::process::Command::new(&copy)
        .args(["--held", "--ticks", "1", "--hash"])
        .output()
        .unwrap();
    let logged = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), logged, path)
}

/// Each example that reads a bundle starts with none beside it, and refuses one
/// it cannot read by its path and the cause.
#[test]
fn an_example_refuses_a_bundle_it_cannot_read_and_starts_with_none() {
    for (example, bundle) in EXAMPLES {
        let (started_bare, logged, _) = started(example, bundle, |_| {});
        assert!(started_bare, "{example} with no bundle beside it: {logged}");
        let directory = |path: &Path| std::fs::create_dir(path).unwrap();
        let (ran, logged, path) = started(example, bundle, directory);
        assert!(
            !ran && logged.contains(&path.display().to_string()) && logged.contains("directory"),
            "{example} beside an unreadable {bundle} ended {ran}: {logged}"
        );
    }
}

/// An example on the Metal screen calls that screen's entry in every build,
/// so it draws on the Metal executor or refuses: with no bundle beside it, a
/// held run that asks for its picture fails, writes none and never stays on
/// wgpu. Where the executor makes a device the refusal is the missing
/// bundle's; where it serves no device, the executor's.
#[test]
fn a_native_example_with_no_bundle_refuses_to_draw_and_never_stays_on_wgpu() {
    for (example, _) in EXAMPLES {
        let copy = common::scratch(example);
        std::fs::copy(common::example(example), &copy).unwrap();
        let png = copy.with_extension("png");
        let out = std::process::Command::new(&copy)
            .args(["--held", "--ticks", "1", "--screenshot"])
            .arg(&png)
            .output()
            .unwrap();
        let logged = String::from_utf8_lossy(&out.stderr);
        let refused = [
            "the game gave no shader bundle; fix: ",
            "the Metal executor",
            "the Vulkan executor",
        ];
        assert!(
            !out.status.success()
                && !png.exists()
                && refused.iter().any(|words| logged.contains(words))
                && !logged.contains("stays on wgpu"),
            "{example} with no bundle beside it ended {} and logged: {logged}",
            out.status
        );
    }
}
