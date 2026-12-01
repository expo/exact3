//! The start reads the app's identity once, with the compile, and opens the rows only when
//! the authored `app.json` states that same id: a manifest that changes after the compile,
//! or a generated `.shells/app.json` (which the compile prefers) naming another id, refuses
//! the start by name. A generated manifest alone does not state the app's id.

use super::super::origin::launch_compiled;
use super::*;

/// The fixture's manifest with `id` as its app's id.
fn manifest(id: &str) -> String {
    let text = std::fs::read_to_string(app().join("app.json")).unwrap();
    assert_eq!(text.matches("dev.exact.notes").count(), 1);
    text.replace("dev.exact.notes", id)
}

/// Compiled under `dev.exact.a`, its manifest then changed to `dev.exact.b`: the start is
/// refused, naming both ids and the file the compile read, and opens nothing. So a manifest
/// that changes after the compile never moves the rows to another id's partition.
#[test]
fn a_manifest_changed_after_the_compile_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    exact_session_copy(dir.path());
    let app = dir.path();
    std::fs::write(app.join("app.json"), manifest("dev.exact.a")).unwrap();
    let data = tempfile::tempdir().unwrap();
    let data = data.path().join("rows");
    let compiled = contract::compile_path_collection_mapped(&app.join("app.contract")).unwrap();
    std::fs::write(app.join("app.json"), manifest("dev.exact.b")).unwrap();
    let (tell, inbox) = mpsc::channel();
    let shared = Shared::default();
    let door = |w| Counting(w, shared);
    let started = launch_compiled(&inbox, tell, app, compiled, Some(data.clone()), door);
    let refusal = format!(
        "the collection `notes` is kept under the app's id, and app.json states \
         `dev.exact.b` where the compile read `dev.exact.a` from `{}`: make both state \
         one id",
        app.join("app.json").display()
    );
    assert_eq!(started.map(drop), Err(refusal));
    assert!(!data.exists(), "nothing is opened");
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

/// Authored and generated manifests both name `dev.exact.a`; a note is added. With the
/// authored id changed to `dev.exact.b` and `.shells/app.json` left at `dev.exact.a`, the
/// start is refused by name, naming both ids and the generated file, and nothing is
/// opened: `dev.exact.a`'s rows are not served to the app whose authored id is
/// `dev.exact.b`.
#[test]
fn a_generated_manifest_that_names_another_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    exact_session_copy(app);
    std::fs::create_dir(app.join(".shells")).unwrap();
    std::fs::write(app.join(".shells/app.json"), manifest("dev.exact.a")).unwrap();
    std::fs::write(app.join("app.json"), manifest("dev.exact.a")).unwrap();
    let data = tempfile::tempdir().unwrap();
    let data = data.path().canonicalize().unwrap();
    let mut first = launched_at(app, &data, Counting).unwrap();
    first.add("under a");
    first.settle();
    drop(first);
    std::fs::write(app.join("app.json"), manifest("dev.exact.b")).unwrap();
    let before = super::shape::files(&data);
    let started = launched_at(app, &data, Counting).map(drop);
    let generated = app.join(".shells/app.json");
    let refusal = format!(
        "the collection `notes` is kept under the app's id, and app.json states \
         `dev.exact.b` where the compile read `dev.exact.a` from `{}`: make both state \
         one id",
        generated.display()
    );
    assert_eq!(started, Err(refusal));
    assert_eq!(super::shape::files(&data), before, "nothing is opened");
}

/// A plain app, its authored and generated manifests naming two ids, starts as on `main`:
/// the ids are compared only for an origin collection's rows.
#[test]
fn a_plain_app_starts_whatever_its_generated_manifest_names() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("hello");
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    crate::copy_app(&hello, &app).unwrap();
    let text = std::fs::read_to_string(app.join("app.json")).unwrap();
    std::fs::create_dir(app.join(".shells")).unwrap();
    let generated = text.replace("com.exact.hello", "com.exact.other");
    std::fs::write(app.join(".shells/app.json"), generated).unwrap();
    let session = dir.path().join("session");
    let data = dir.path().join("data");
    let hosts = crate::Hosts::default();
    let unused = std::sync::Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let given = Some(data.clone());
    let started = crate::start_app_with_data(&session, &app, hosts, unused, given).unwrap();
    assert!(matches!(started, Started::New(_)));
    let client = crate::client::Client::connect(&session).unwrap();
    let opened = client.call(Op::Open("/".into()));
    assert!(matches!(opened, Ok(api::Answer::Opened(_))), "{opened:?}");
    client.call(Op::Close).unwrap();
    assert!(!data.exists(), "no rows are opened");
}

/// Rows under `dev.exact.a`, its authored and generated manifests both then changed to
/// `dev.exact.b`: the refusal names the stored collection and both files. Following it,
/// `dev.exact.a` stated in both, the start opens the rows; stated in the authored file
/// alone, it is the generated file's refusal instead.
#[test]
fn the_other_apps_remedy_names_each_file_that_states_the_id_and_following_it_opens_the_rows() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    exact_session_copy(app);
    std::fs::create_dir(app.join(".shells")).unwrap();
    let (authored, generated) = (app.join("app.json"), app.join(".shells/app.json"));
    let state = |id: &str| {
        std::fs::write(&authored, manifest(id)).unwrap();
        std::fs::write(&generated, manifest(id)).unwrap();
    };
    state("dev.exact.a");
    let data = tempfile::tempdir().unwrap();
    let data = data.path().canonicalize().unwrap();
    let mut first = launched_at(app, &data, Counting).unwrap();
    first.add("under a");
    first.settle();
    drop(first);
    state("dev.exact.b");
    let refused = launched_at(app, &data, Counting).map(drop);
    let whose = format!(
        "the rows in `{}` are the collection `notes` of the app with id `dev.exact.a`, and \
         this app's id is `dev.exact.b`: to open them, state `dev.exact.a` as `app.id` in \
         `{}` and `{}`",
        data.display(),
        authored.display(),
        generated.display()
    );
    assert_eq!(refused, Err(whose));
    std::fs::write(&authored, manifest("dev.exact.a")).unwrap();
    let half = launched_at(app, &data, Counting).map(drop).unwrap_err();
    assert!(half.contains("make both state one id"), "{half}");
    state("dev.exact.a");
    let opened = launched_at(app, &data, Counting).unwrap();
    let titles: Vec<_> = opened.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["under a"]);
}
