//! The development entries on [`Collecting`]: an engine opened from an app compiled with its
//! source map reads its scene by plan site; a title typed through
//! [`Collecting::type_from_host`] and an add through the ordinary dispatch reach the door as
//! one edit and the read its answer demands; and a publication left due is run before the
//! entry returns. The seed is an entry that skips the publish.

use super::*;
use exact_collection_api::origin::OriginInterim;
use exact_collection_door::OriginPort;

const APP: &str = "dev.exact.notes";
pub(super) const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  view
    column
      input value=draft input=typeTitle aria-label="New title" testId="draft"
      button "Add note" press=add testId="add"
      list virtualized=true height=384 estimated-item-height=48 testId="notes"
        for n in notes
          row height=48 testId=`row-${n.id}`
            text n.title
"#;

type Typing = fn(&mut Collecting, &str, String) -> Result<Option<bool>, Verdict>;

/// The seed: the inner engine's typing, with no publication after it.
fn unpublished(me: &mut Collecting, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
    me.engine.type_from_host(test_id, text)
}

fn compiled() -> (tempfile::TempDir, contract::CompiledCollection) {
    compiled_from(NOTES)
}

/// `source` compiled as an app's `app.contract`, with its development map.
pub(super) fn compiled_from(source: &str) -> (tempfile::TempDir, contract::CompiledCollection) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let app = contract::compile_path_collection_mapped(&dir.path().join("app.contract"));
    (dir, app.unwrap())
}

pub(super) fn origin() -> Origin {
    let mut next = 0u8;
    let draws = Draws::Live(Box::new(move || {
        next += 1;
        [next; 16]
    }));
    let app_id = APP.into();
    Origin {
        app_id,
        epoch: 1,
        draws,
    }
}

/// The port the door's work is answered by, over the catalog the plan declares.
pub(super) fn port(app: &contract::CompiledCollection) -> OriginInterim<'static> {
    let catalog = Box::leak(Box::new(descriptor(&app.plan, APP).unwrap()));
    OriginInterim::admit(catalog, APP, "notes").unwrap()
}

pub(super) fn present(engine: &mut Collecting) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}

/// Answer every released item until none is released; the kinds answered, in order.
pub(super) fn serve(
    engine: &mut Collecting,
    port: &mut OriginInterim<'static>,
) -> Vec<CollectionKind> {
    let mut kinds = Vec::new();
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            return kinds;
        }
        for CollectionWork { capability, op } in work {
            kinds.push(op.kind());
            let reply = match op {
                CollectionOp::Open { app_id, name } => {
                    CollectionReply::Opened(port.open(&app_id, &name))
                }
                CollectionOp::Edit(edit) => CollectionReply::Edited(port.edit(edit)),
                CollectionOp::Read { from, limit } => {
                    CollectionReply::Read(port.read(&from, false, limit))
                }
            };
            assert_eq!(
                engine.deliver_collection(&capability, reply),
                Verdict::Accepted
            );
            present(engine);
        }
    }
}

/// Type `title` into the draft and press add, as a host does.
pub(super) fn typed(engine: &mut Collecting, title: &str) {
    let typed = engine.type_from_host("draft", title.into());
    assert_eq!(typed, Ok(Some(false)));
    let add = node(engine, "add");
    assert_eq!(engine.post(Event::Press { node: add }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(engine);
}

fn node(engine: &mut Collecting, test_id: &str) -> Node {
    let find = Question::Find {
        test_id: test_id.into(),
    };
    match engine.sync(find) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("find {test_id}: {other:?}"),
    }
}

/// What the door and the window show after typing through `typing` and adding.
fn typed_then_added(typing: Typing) -> Result<(), String> {
    use CollectionKind::{Open, Read};
    let (_dir, app) = compiled();
    let mut engine = Collecting::compiled(&app, 7, origin())?;
    let mut port = port(&app);
    engine.open("/").map_err(|e| format!("{e:?}"))?;
    present(&mut engine);
    assert_eq!(serve(&mut engine, &mut port), [Open, Read]);
    // A title typed through the entry, then an add through the ordinary dispatch.
    assert_eq!(
        typing(&mut engine, "draft", "first".into()),
        Ok(Some(false))
    );
    let add = node(&mut engine, "add");
    assert_eq!(engine.post(Event::Press { node: add }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(&mut engine);
    let work = engine.take_collection_work();
    let edits: Vec<_> = (work.iter())
        .filter_map(|w| match &w.op {
            CollectionOp::Edit(edit) => Some(edit.writes.clone()),
            _ => None,
        })
        .collect();
    let title = records::Value::Text("first".into());
    let added = matches!(&edits[..], [writes] if matches!(&writes[..],
        [Write::Add(row)] if row.fields.get(1) == Some(&title)));
    if work.len() != 1 || !added {
        return Err(format!(
            "the typed title and the add are one edit: {edits:?}"
        ));
    }
    let answer = |port: &mut OriginInterim<'static>, op: &CollectionOp| match op {
        CollectionOp::Edit(edit) => CollectionReply::Edited(port.edit(edit.clone())),
        other => panic!("an edit, not {other:?}"),
    };
    for CollectionWork { capability, op } in work {
        let reply = answer(&mut port, &op);
        assert_eq!(
            engine.deliver_collection(&capability, reply),
            Verdict::Accepted
        );
    }
    present(&mut engine);
    let demanded: Vec<_> = (engine.take_collection_work().into_iter())
        .map(|w| w.op.kind())
        .collect();
    if demanded != [Read] {
        return Err(format!("the edit's answer demands one read: {demanded:?}"));
    }
    // A publication left due is run before the entry returns, as `run` runs it. No turn a
    // typing entry drains on this fixture leaves one due (an add, a named add, a turn
    // refused after its write, a refused edit), so the mark is set here.
    let due = |engine: &mut Collecting| engine.engine.selected_runner().unwrap().data().due;
    for typed in ["second", "third"] {
        engine.engine.selected_runner().unwrap().data().due = true;
        let turns = engine.next_turn_index();
        assert_eq!(typing(&mut engine, "draft", typed.into()), Ok(Some(false)));
        let published = engine.next_turn_index() - turns;
        if due(&mut engine) || published != 2 {
            return Err(format!(
                "the publication due is run before the entry returns: due {}, {published} turns",
                due(&mut engine)
            ));
        }
    }
    let draft = engine.interim().state(&["draft".into()]);
    assert_eq!(draft, Ok(vec!["\"third\"".into()]));
    Ok(())
}

#[test]
fn a_typed_title_and_an_add_reach_the_door_as_one_edit_and_its_read() {
    assert_eq!(typed_then_added(Collecting::type_from_host), Ok(()));
}

#[test]
fn an_entry_that_skips_the_publish_is_refused() {
    let refused = typed_then_added(unpublished).expect_err("the seed is refused");
    assert!(refused.contains("before the entry returns"), "{refused}");
}

/// An engine opened from the compiled app carries its source map: its scene names each
/// node's plan site; one opened from the envelope alone has none.
#[test]
fn a_compiled_engine_carries_its_source_map() {
    let (_dir, app) = compiled();
    let mut engine = Collecting::compiled(&app, 7, origin()).unwrap();
    engine.open("/").unwrap();
    let scene = engine.interim().scene();
    let draft = scene.iter().find(|m| m.test_id.as_deref() == Some("draft"));
    assert!(
        draft.is_some(),
        "the mapped scene names its nodes: {scene:?}"
    );
    let platform = Box::new(Fixed);
    let links = exact_engine_interim::Links::ALL;
    let viewport = exact_engine_interim::DEFAULT_VIEWPORT;
    let mut bare = Collecting::new(&app.envelope, 7, platform, viewport, links, origin()).unwrap();
    bare.open("/").unwrap();
    assert!(bare.interim().scene().is_empty(), "no map, no mapped scene");
}

/// A measure for an engine opened from the envelope alone.
struct Fixed;

impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
