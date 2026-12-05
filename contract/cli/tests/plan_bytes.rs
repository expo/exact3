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
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::{
        Acknowledgement, Answered, Engine, Event, Metrics, Question, Reply, StyledPlatform,
        Verdict, Viewport,
    };
    use exact_plan::Plan;
    use exact_style_api::metrics::Column;

    struct Measured;
    impl StyledPlatform for Measured {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let width = match r.width {
                exact_scene::text::AxisOffer::Definite(w) => w,
                exact_scene::text::AxisOffer::MinContent => 0.,
                exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
            };
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
            let advance = size / 2.;
            let wrap = ((width / advance).floor() as usize).max(1);
            let n = text.chars().count();
            let lines = n.max(1).div_ceil(wrap);
            Metrics::new(
                (advance * n.min(wrap) as f32).min(width),
                size * lines as f32,
                size * 0.8,
            )
        }
    }

    let ack = |engine: &mut CoreEngine, rev: &exact_engine_api::Revision| {
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                rev.header.session,
                rev.header.revision,
                rev.header.generation,
            )),
            Verdict::Accepted
        );
    };
    let contains_utf8 = |rev: &exact_engine_api::Revision, needle: &str| {
        rev.utf8
            .windows(needle.len())
            .any(|w| w == needle.as_bytes())
    };
    let json_reply = |body: &[u8]| Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_vec(),
    };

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
    let plan = Plan::decode(&contract::compile(&src).unwrap().encode()).unwrap();
    let inputs = HostInputs {
        viewport: Viewport {
            width: 800.0,
            height: 600.0,
            font: 16.0,
        },
        platform: Box::new(Measured),
        column: Column::Web,
    };
    let mut engine = CoreEngine::new(&plan, 1, inputs).unwrap();
    assert_eq!(engine.open("/notes/1").unwrap(), "/notes/1");
    let first_rev = engine.take_revision().unwrap().expect("initial revision");
    ack(&mut engine, &first_rev);

    let first_work = engine.take_work();
    let detail_1 = first_work
        .iter()
        .find(|w| w.url.ends_with("/notes/1"))
        .expect("in-flight fetch for /notes/1")
        .clone();

    // Type a screen-local draft on /notes/1 while its fetch is still in flight.
    let Answered::Node(Some(title_node)) = engine
        .sync(Question::Find {
            test_id: "title".into(),
        })
        .unwrap()
    else {
        panic!("expected title input on /notes/1");
    };
    assert_eq!(
        engine.post(Event::Text {
            node: title_node,
            text: "Draft on note 1".into(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let edited_rev = engine.take_revision().unwrap().expect("edited revision");
    assert!(
        contains_utf8(&edited_rev, "Draft on note 1"),
        "expected edited draft in revision"
    );
    ack(&mut engine, &edited_rev);

    // Entity-changing replace `/notes/1` -> `/notes/2`: atomically resets
    // NoteDetail's screen-local draft and cancels the in-flight `/notes/1` fetch.
    assert_eq!(engine.replace("/notes/2"), Verdict::Accepted);
    let replaced_rev = engine.take_revision().unwrap().expect("replaced revision");
    assert!(
        !contains_utf8(&replaced_rev, "Draft on note 1"),
        "replacing /notes/1 with /notes/2 must reset NoteDetail's draft"
    );
    ack(&mut engine, &replaced_rev);

    let next_work = engine.take_work();
    let detail_2 = next_work
        .iter()
        .find(|w| w.url.ends_with("/notes/2"))
        .expect("new fetch for /notes/2")
        .clone();

    // Late reply for cancelled /notes/1 is ignored/refused.
    let stale_verdict = engine.deliver(
        &detail_1.capability,
        json_reply(br#"{"id":1,"title":"Stale note 1"}"#),
    );
    assert_ne!(
        stale_verdict,
        Verdict::Accepted,
        "expected /notes/1 fetch to be cancelled"
    );
    if let Some(rev) = engine.take_revision().unwrap() {
        assert!(!contains_utf8(&rev, "Stale note 1"));
        ack(&mut engine, &rev);
    }

    // Deliver /notes/2 and verify it populates cleanly without /notes/1's draft.
    assert_eq!(
        engine.deliver(
            &detail_2.capability,
            json_reply(br#"{"id":2,"title":"Note 2"}"#),
        ),
        Verdict::Accepted
    );
    let loaded_rev = engine.take_revision().unwrap().expect("loaded revision");
    assert!(
        contains_utf8(&loaded_rev, "Note 2"),
        "expected loaded Note 2 title"
    );
    assert!(
        !contains_utf8(&loaded_rev, "Draft on note 1"),
        "stale /notes/1 draft must not survive"
    );
}
