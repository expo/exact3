//! Hostless verification of `CoreEngine` `KeptAnswers` (`LLP 1240.002` D4, `LLP 1162.000` D2).
use super::*;
use crate::failure_tests::test_host;

const KEPT_NOTES: &str = r#"routes nav
  home "/"
  item "/item/:id"

shape Note
  title: string

source loadNote(id: string) as shape Note
  url "https://notes.example/notes/{id}"

component App
  state clicks = 0
  resource note = loadNote(top(nav).params.id) as shape Note else empty(title="loading") keep
  action bump()
    clicks = clicks + 1
  view
    view
      text note.title
      text pending(note) ? "pending" : "ready"
      text current(note) ? "current" : "stale"
      button clicks.toString() press=bump
"#;

fn apply_and_texts(
    engine: &mut CoreEngine,
    scene: &mut exact_scene::Snapshot,
) -> (Vec<String>, Vec<u32>) {
    let rev = engine.take_revision().unwrap().expect("revision");
    scene.apply(&rev).expect("apply revision");
    engine.acknowledge(Acknowledgement::new(
        rev.header.session,
        rev.header.revision,
        rev.header.generation,
    ));
    let tables = scene.tables();
    let texts: Vec<String> = tables
        .sides
        .texts
        .values()
        .map(|(_, s)| s.clone())
        .collect();
    let interactive: Vec<u32> = tables
        .items
        .iter()
        .filter(|i| i.node.flags & exact_scene::flag::PRESSABLE != 0)
        .map(|i| i.node.node)
        .collect();
    (texts, interactive)
}

#[test]
fn core_kept_first_frame_round_trip_and_invariants_1240_002() {
    let plan = contract::compile(KEPT_NOTES).expect("compile kept plan");
    let vp = Viewport {
        width: 390.,
        height: 844.,
        font: 16.,
    };

    // Session A: boots cold -> placeholder -> delivers live response -> produces kept image.
    let mut a = CoreEngine::new(&plan, 1, test_host(vp)).unwrap();
    let mut scene_a = exact_scene::Snapshot::default();
    assert_eq!(a.open("/item/42").unwrap(), "/item/42");
    assert_eq!(
        a.take_kept(),
        None,
        "no kept image before live answer lands"
    );
    let (cold_texts, _) = apply_and_texts(&mut a, &mut scene_a);
    assert!(cold_texts.iter().any(|t| t == "loading"), "{cold_texts:?}");
    assert!(cold_texts.iter().any(|t| t == "pending"), "{cold_texts:?}");
    assert!(cold_texts.iter().any(|t| t == "stale"), "{cold_texts:?}");

    let work_a = a.take_work();
    assert_eq!(work_a.len(), 1);
    assert_eq!(work_a[0].url, "https://notes.example/notes/42");

    // A `Cache-Control: no-store` response must NEVER be kept (LLP 1240.002 D4).
    let mut a_nostore = CoreEngine::new(&plan, 2, test_host(vp)).unwrap();
    a_nostore.open("/item/42").unwrap();
    let w_ns = a_nostore.take_work();
    assert_eq!(
        a_nostore.deliver(
            &w_ns[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "private, no-store".into())],
                body: br#"{"title":"secret"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    assert_eq!(
        a_nostore.take_kept(),
        None,
        "Cache-Control: no-store must never produce a kept image"
    );

    // Normal cacheable reply on Session A -> kept image emitted once.
    assert_eq!(
        a.deliver(
            &work_a[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "max-age=60".into())],
                body: br#"{"title":"Hello Kept"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let image = a.take_kept().expect("kept image emitted after live answer");
    assert!(!image.is_empty());
    // Cost law: calling take_kept again or committing an unrelated turn produces None (0 bytes).
    assert_eq!(
        a.take_kept(),
        None,
        "second take_kept without change is None"
    );
    let (_, interactive) = apply_and_texts(&mut a, &mut scene_a);
    let bump_node = *interactive.first().expect("interactive bump");
    a.post(Event::Press { node: bump_node });
    assert_eq!(a.run(), Verdict::Accepted);
    assert_eq!(
        a.take_kept(),
        None,
        "unrelated state turn must encode 0 kept bytes"
    );

    // Session B: boots offline with Session A's image at commit 0!
    let mut b = CoreEngine::new(&plan, 3, test_host(vp)).unwrap();
    let mut scene_b = exact_scene::Snapshot::default();
    assert_eq!(b.open_kept("/item/42", &image).unwrap(), "/item/42");
    // Already-open session must refuse open_kept with fix "call open".
    let reopened = b.open_kept("/item/42", &image).unwrap_err();
    assert_eq!(reopened.fix, "call open");

    // Commit 0 renders Session A's kept value while pending == true and current == false.
    let (kept_texts, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(
        kept_texts.iter().any(|t| t == "Hello Kept"),
        "commit 0 must show kept answer: {kept_texts:?}"
    );
    assert!(
        kept_texts.iter().any(|t| t == "pending"),
        "commit 0 must still be pending live refresh: {kept_texts:?}"
    );
    assert!(
        kept_texts.iter().any(|t| t == "stale"),
        "commit 0 must mark current(note) == false until live reply lands: {kept_texts:?}"
    );
    assert_eq!(b.take_kept(), None, "unmodified boot image is not dirty");

    // Live refresh is still issued and updates commit 1 to fresh answer + current == true.
    let work_b = b.take_work();
    assert_eq!(work_b.len(), 1);
    assert_eq!(
        b.deliver(
            &work_b[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: br#"{"title":"Fresh Answer"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let (fresh_texts, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(
        fresh_texts.iter().any(|t| t == "Fresh Answer"),
        "{fresh_texts:?}"
    );
    assert!(fresh_texts.iter().any(|t| t == "ready"), "{fresh_texts:?}");
    assert!(
        fresh_texts.iter().any(|t| t == "current"),
        "{fresh_texts:?}"
    );
    assert!(
        b.take_kept().is_some(),
        "updated fresh answer dirties kept image"
    );

    // Session C: different route (/item/99) must NOT show /item/42's kept value.
    let mut c = CoreEngine::new(&plan, 4, test_host(vp)).unwrap();
    let mut scene_c = exact_scene::Snapshot::default();
    assert_eq!(c.open_kept("/item/99", &image).unwrap(), "/item/99");
    let (wrong_route, _) = apply_and_texts(&mut c, &mut scene_c);
    assert!(
        wrong_route.iter().any(|t| t == "loading"),
        "different request key must fall back to placeholder: {wrong_route:?}"
    );

    // Session D: corrupt bytes must NEVER refuse a boot that open() accepts.
    let mut d = CoreEngine::new(&plan, 5, test_host(vp)).unwrap();
    let mut scene_d = exact_scene::Snapshot::default();
    assert_eq!(
        d.open_kept("/item/42", b"CORRUPT_EXKP").unwrap(),
        "/item/42"
    );
    let (corrupt_texts, _) = apply_and_texts(&mut d, &mut scene_d);
    assert!(
        corrupt_texts.iter().any(|t| t == "loading"),
        "{corrupt_texts:?}"
    );
}
