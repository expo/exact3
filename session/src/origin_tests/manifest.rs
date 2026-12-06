//! The start reads the app's identity once, with the compile, and opens the rows only when
//! the authored `app.json` states that same id: a manifest that changes after the compile,
//! or a generated `.shells/app.json` with a current source stamp naming another id,
//! refuses the start by name. The authored manifest supplies the partition identity.

use super::super::origin::{launch_prepared, PreparedCollection};
use super::*;
use exact_engine_interim::Declared;

/// The fixture's manifest with `id` as its app's id.
fn manifest(id: &str) -> String {
    let text = std::fs::read_to_string(app().join("app.json")).unwrap();
    assert_eq!(text.matches("dev.exact.notes").count(), 1);
    text.replace("dev.exact.notes", id)
}

fn stamp(app: &Path) {
    let digest = match std::fs::read(app.join("app.json")) {
        Ok(bytes) => contract::plan_digest(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "none".into(),
        Err(error) => panic!("read the manifest fixture: {error}"),
    };
    std::fs::write(app.join(".shells/app-source.sha256"), digest).unwrap();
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
    let started =
        PreparedCollection::validate(app, compiled, Some(data.clone())).and_then(|prepared| {
            let prepare = || Ok(());
            launch_prepared::<_, Declared>(&inbox, tell, app, prepared, prepare, door)
        });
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
        stamp(app);
        let data = tempfile::tempdir().unwrap();
        let data = data.path().join("rows");
        let started = launched_at(app, &data, Counting).map(drop);
        assert_eq!(started, Err(refusal.to_owned()), "{authored:?}");
        assert!(!data.exists(), "{authored:?}: nothing is opened");
    }
}

/// A stale generated id cannot reopen another app's partition. A generated
/// manifest with a current stamp and a conflicting id also refuses the start.
#[test]
fn a_generated_manifest_that_names_another_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    exact_session_copy(app);
    std::fs::create_dir(app.join(".shells")).unwrap();
    std::fs::write(app.join(".shells/app.json"), manifest("dev.exact.a")).unwrap();
    std::fs::write(app.join("app.json"), manifest("dev.exact.a")).unwrap();
    stamp(app);
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let mut first = launched_at(app, &data, Counting).unwrap();
    first.add("under a");
    first.settle();
    drop(first);
    std::fs::write(app.join("app.json"), manifest("dev.exact.b")).unwrap();
    let before = super::shape::files(scratch.path());
    let stale = launched_at(app, &data, Counting).map(drop).unwrap_err();
    assert!(
        stale.contains("its rows were written under another app id")
            && stale.contains("`dev.exact.b`"),
        "{stale}"
    );
    super::shape::assert_files(scratch.path(), &before);
    stamp(app);
    let started = launched_at(app, &data, Counting).map(drop);
    let generated = app.join(".shells/app.json");
    let refusal = format!(
        "the collection `notes` is kept under the app's id, and app.json states \
         `dev.exact.b` where the compile read `dev.exact.a` from `{}`: make both state \
         one id",
        generated.display()
    );
    assert_eq!(started, Err(refusal));
    super::shape::assert_files(scratch.path(), &before);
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
    stamp(&app);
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
/// `dev.exact.b`: the partition refuses the other id. Restoring `dev.exact.a` in both
/// opens the rows. Restoring the authored id invalidates the earlier stamp.
#[test]
fn restoring_the_app_id_in_both_manifests_opens_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    exact_session_copy(app);
    std::fs::create_dir(app.join(".shells")).unwrap();
    let (authored, generated) = (app.join("app.json"), app.join(".shells/app.json"));
    let state = |id: &str| {
        std::fs::write(&authored, manifest(id)).unwrap();
        std::fs::write(&generated, manifest(id)).unwrap();
        stamp(app);
    };
    state("dev.exact.a");
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let mut first = launched_at(app, &data, Counting).unwrap();
    first.add("under a");
    first.settle();
    drop(first);
    state("dev.exact.b");
    let before = super::shape::files(scratch.path());
    let refused = launched_at(app, &data, Counting).map(drop);
    let whose = format!(
        "the collection `notes` cannot open {}: its rows were written under another app id \
         or collection name than `dev.exact.b` / `notes`. To open them, restore the id and \
         name they were written under. To start with no development rows, move the directory aside.",
        data.display()
    );
    assert_eq!(refused, Err(whose));
    super::shape::assert_files(scratch.path(), &before);
    std::fs::write(&authored, manifest("dev.exact.a")).unwrap();
    let restored = launched_at(app, &data, Counting).unwrap();
    let titles: Vec<_> = restored
        .window()
        .into_iter()
        .map(|(_, title)| title)
        .collect();
    assert_eq!(titles, ["under a"]);
    drop(restored);
    state("dev.exact.a");
    let opened = launched_at(app, &data, Counting).unwrap();
    let titles: Vec<_> = opened.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["under a"]);
}

/// Rows another app wrote are named as the store's catalog holds them, the collection's
/// stored name with the stored app id, not as the opening app declares its collection; the
/// sentence is the one the session gave before the shared start. The native store refuses
/// another app's partition before its catalog is read, so the start's refusal is built here.
#[test]
fn rows_another_app_wrote_are_named_by_their_stored_collection() {
    let dir = tempfile::tempdir().unwrap();
    exact_session_copy(dir.path());
    let app = dir.path();
    let path = app.join(".exact/data");
    let refused = exact_origin_start::StartRefused {
        name: "notes".into(),
        path: path.clone(),
        why: exact_origin_start::Why::OtherApp {
            app: "dev.exact.other".into(),
            name: "kept".into(),
        },
    };
    let said = super::super::origin::rendered(app, "dev.exact.notes", refused);
    let main = format!(
        "the rows in `{}` are the collection `kept` of the app with id `dev.exact.other`, and \
         this app's id is `dev.exact.notes`: to open them, state `dev.exact.other` as `app.id` \
         in `{}`",
        path.display(),
        app.join("app.json").display()
    );
    assert_eq!(said, main);
}
