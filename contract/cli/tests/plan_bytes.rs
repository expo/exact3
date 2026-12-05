//! Inspection sites leave every accepted corpus plan byte unchanged.
use std::path::Path;

#[test]
fn corpus_plan_bytes_and_digest_do_not_move() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus");
    let mut files: Vec<_> = std::fs::read_dir(&corpus)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "contract"))
        .collect();
    files.sort();
    let mut rows = String::new();
    for path in files {
        let Ok(plan) = contract::compile_path(&path) else {
            continue;
        };
        let bytes = plan.encode();
        let (mapped, _) = contract::compile_path_mapped(&path).unwrap();
        assert_eq!(bytes, mapped.encode(), "{}", path.display());
        for development in [false, true] {
            let (publication, _) =
                contract::compile_path_mapped_with_omissions(&path, development).unwrap();
            assert_eq!(bytes, publication.encode(), "{}", path.display());
        }
        rows.push_str(&format!(
            "{} {} {}\n",
            path.file_name().unwrap().to_str().unwrap(),
            bytes.len(),
            contract::plan_digest(&bytes)
        ));
    }
    assert_eq!(rows, include_str!("fixtures/plan-bytes.txt"));
}

#[test]
fn publication_keeps_each_surface_call_signature_beside_the_plan() {
    use contract_lower::SurfaceType::*;
    let entry =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/surface-signature.contract");
    let row = Record(vec![
        ("label".into(), String),
        ("title".into(), String),
        ("count".into(), Number),
    ]);
    let plain = contract::compile_path(&entry).unwrap().encode();
    for development in [false, true] {
        let (plan, map) =
            contract::compile_path_mapped_with_omissions(&entry, development).unwrap();
        assert_eq!(plain, plan.encode());
        assert_eq!(plan.surfaces.len(), 2);
        assert_eq!(
            map.surface_signature(exact_plan::SurfacesId(0)).unwrap(),
            [List(Box::new(row.clone())), Bool, Number]
        );
        assert_eq!(
            map.surface_signature(exact_plan::SurfacesId(1)).unwrap(),
            [row.clone(), String]
        );
    }
}

#[test]
fn notes_replace_resets_screen_draft_and_cancels_inflight_fetch() {
    use exact_kernel::{Kernel, PropId};
    use exact_runner::{DataError, DataSource, Event, Outcome, Response, Runner, Value};

    struct PendingData;
    impl DataSource for PendingData {
        fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
    }

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes/app.contract");
    // Exercise entity-changing `replace(nav, path("note", id))` directly on `apps/notes`:
    // replacing `/notes/1` with `/notes/2` keeps the same stack entry id while resetting
    // NoteDetail's screen-local draft and cancelling the in-flight `/notes/1` fetch.
    let src = std::fs::read_to_string(&path)
        .unwrap()
        .replace(" color=\"note.ink\"", "")
        .replace(
            "  action open(id: Id<Note, number>)\n    nav = push(nav, path(\"note\", id))\n",
            "  action open(id: Id<Note, number>)\n    nav = push(nav, path(\"note\", id))\n  action swap(id: string)\n    nav = replace(nav, path(\"note\", id))\n",
        );
    let plan = contract::compile(&src).unwrap();
    let mut r = Runner::boot(
        plan,
        PendingData,
        Kernel::with_monospace(),
        Default::default(),
        "/notes/1",
    )
    .unwrap();
    let first_work = r.take_requests();
    let detail_1 = first_work
        .iter()
        .find(|w| w.target == "detail")
        .expect("in-flight fetch for /notes/1");
    let detail_1_ticket = detail_1.ticket;

    // Type a screen-local draft on /notes/1 while its fetch is still in flight.
    let title_key = r.kernel().find_by_test_id("title")[0];
    let title_node = r.kernel().node_by_key(title_key).unwrap().id;
    r.dispatch(title_node, Event::Input("Draft on note 1".into()))
        .unwrap();
    let title_after_edit = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("title")[0])
        .unwrap()
        .props
        .str(PropId::Value)
        .map(str::to_owned);
    assert_eq!(title_after_edit.as_deref(), Some("Draft on note 1"));

    // Entity-changing replace `/notes/1` -> `/notes/2`: atomically resets
    // NoteDetail's screen-local draft and cancels the in-flight `/notes/1` fetch.
    r.act("swap", vec![Value::str("2")]).unwrap();
    assert!(
        !r.pending().iter().any(|(_, t)| *t == detail_1_ticket),
        "expected /notes/1 fetch {detail_1_ticket} to be cancelled"
    );
    let next_work = r.take_requests();
    let detail_2 = next_work
        .iter()
        .find(|w| w.target == "detail")
        .expect("new fetch for /notes/2");
    // Late reply for cancelled /notes/1 is ignored.
    let _ = r.fulfill(
        detail_1_ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":1,"title":"Stale note 1"}"#.to_vec(),
        }),
    );
    // Only one title field exists (in-place replace) and its draft is reset.
    let titles = r.kernel().find_by_test_id("title");
    assert_eq!(titles.len(), 1);
    let title_on_2 = r
        .kernel()
        .node_by_key(titles[0])
        .unwrap()
        .props
        .str(PropId::Value)
        .map(str::to_owned);
    assert_eq!(title_on_2.as_deref(), Some(""));
    // Deliver /notes/2 and verify it populates cleanly without /notes/1's draft.
    r.fulfill(
        detail_2.ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":2,"title":"Note 2"}"#.to_vec(),
        }),
    )
    .unwrap();
    let title_loaded_2 = r
        .kernel()
        .node_by_key(r.kernel().find_by_test_id("title")[0])
        .unwrap()
        .props
        .str(PropId::Value)
        .map(str::to_owned);
    assert_eq!(title_loaded_2.as_deref(), Some("Note 2"));
}
