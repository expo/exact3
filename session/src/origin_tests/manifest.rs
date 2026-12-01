//! The start reads the app's identity once, with the compile: a manifest that changes after
//! the compile does not move the rows to another id's partition. An origin app "states an
//! id" only when its authored `app.json` does: a generated `.shells/app.json`, which the
//! compile prefers, does not count.

use super::super::origin::launch_compiled;
use super::*;

/// The fixture's manifest with `id` as its app's id.
fn manifest(id: &str) -> String {
    let text = std::fs::read_to_string(app().join("app.json")).unwrap();
    assert_eq!(text.matches("dev.exact.notes").count(), 1);
    text.replace("dev.exact.notes", id)
}

/// Compiled under `dev.exact.a`, its manifest then changed to `dev.exact.b`, the start
/// keeps the compile's identity: a note added then is there when the app is started again
/// under `dev.exact.a`. A partition holds one app's collection, so had the start taken
/// `dev.exact.b`, the directory would refuse `dev.exact.a`.
#[test]
fn the_start_keeps_the_identity_the_compile_read() {
    let dir = tempfile::tempdir().unwrap();
    exact_session_copy(dir.path());
    let app = dir.path();
    std::fs::write(app.join("app.json"), manifest("dev.exact.a")).unwrap();
    let data = tempfile::tempdir().unwrap();
    let data = data.path().canonicalize().unwrap();
    let compiled = contract::compile_path_collection_mapped(&app.join("app.contract")).unwrap();
    std::fs::write(app.join("app.json"), manifest("dev.exact.b")).unwrap();
    let (tell, inbox) = mpsc::channel();
    let count = Shared::default();
    let shared = count.clone();
    let door = |w| Counting(w, shared);
    let engine = launch_compiled(&inbox, tell, app, compiled, Some(data.clone()), door);
    let mut first = Hostless {
        engine: engine.unwrap(),
        inbox,
        count,
    };
    first.engine.open("/").unwrap();
    first.present();
    first.settle();
    first.add("under a");
    first.settle();
    drop(first);
    std::fs::write(app.join("app.json"), manifest("dev.exact.a")).unwrap();
    let titles =
        |l: Hostless<Counting>| -> Vec<String> { l.window().into_iter().map(|(_, t)| t).collect() };
    let a = launched_at(app, &data, Counting).map(titles);
    assert_eq!(a, Ok(vec!["under a".to_owned()]), "under the compile's id");
}

/// The fixture's sources in `to`.
fn exact_session_copy(to: &Path) {
    crate::copy_app(&app(), to).unwrap();
}

/// A generated `.shells/app.json` stating an id, beside an authored `app.json` that states
/// none, or no authored `app.json` at all: refused, nothing opened.
#[test]
fn a_generated_manifest_does_not_state_the_apps_id() {
    let refusal = "the collection `notes` is kept under the app's id; state `id` in app.json";
    for authored in [Some("{\"name\": \"Notes\"}"), None] {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path();
        exact_session_copy(app);
        std::fs::create_dir(app.join(".shells")).unwrap();
        std::fs::write(app.join(".shells/app.json"), manifest("dev.exact.notes")).unwrap();
        match authored {
            Some(text) => std::fs::write(app.join("app.json"), text).unwrap(),
            None => std::fs::remove_file(app.join("app.json")).unwrap(),
        }
        let data = tempfile::tempdir().unwrap();
        let data = data.path().join("rows");
        let started = launched_at(app, &data, Counting).map(drop);
        assert_eq!(started, Err(refusal.to_owned()), "{authored:?}");
        assert!(!data.exists(), "{authored:?}: nothing is opened");
    }
}
