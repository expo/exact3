//! Verifies that `CoreHost`, the concrete `engine/core`-backed `Host` in
//! `session/host`, passes the official `exact-session-host-conformance` suite
//! on `apps/notes` (LLP 1210.000 D1, D5).

use exact_session_host::{Applied, CoreHost};
use exact_session_host_conformance::conform_with;
use std::path::{Path, PathBuf};

fn app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../apps/notes")
        .canonicalize()
        .expect("the notes app")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(format!("/tmp/exh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_notes(scratch: &Scratch) -> PathBuf {
    let to = scratch.0.join("app");
    std::fs::create_dir_all(to.join("data")).unwrap();
    for file in ["app.contract", "app.forma", "app.json", "slice.toml"] {
        std::fs::copy(app().join(file), to.join(file)).unwrap();
    }
    for file in std::fs::read_dir(app().join("data")).unwrap() {
        let file = file.unwrap().path();
        std::fs::copy(&file, to.join("data").join(file.file_name().unwrap())).unwrap();
    }
    to
}

#[test]
fn the_core_host_conforms_on_notes() {
    let scratch = Scratch::new("core-host");
    let app = copy_notes(&scratch);
    let mut host = CoreHost::launch(&app, &scratch.0.join("host")).expect("CoreHost launches");
    let report = conform_with(&mut host, &app, &scratch.0, None).expect("conformance check runs");
    assert_eq!(
        report.failures,
        [],
        "CoreHost conformance failures: {:#?}",
        report.failures
    );
    assert_eq!(report.edits, vec![Applied::Replayed]);
    let design = std::fs::read(app.join("app.forma")).unwrap();
    assert_eq!(
        design,
        std::fs::read(self::app().join("app.forma")).unwrap(),
        "CoreHost must never mutate the caller's original design file"
    );
}
