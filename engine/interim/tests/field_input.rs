//! A native field submits and defers model text while an edit is queued.
#![cfg(exact_native)]

use exact_engine_api::*;
use exact_engine_interim::{
    CapturedInputs, Interim, Linked, Links, DEFAULT_VIEWPORT, RECEIPTS, WALK,
};
use exact_scene::{Snapshot, Target, Text};

type EngineUnderTest = Interim<CapturedInputs<false, true>>;

#[path = "field_input/submit.rs"]
mod submit;

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 20.,
            height: size,
            baseline: size,
        }
    }
}

fn engine(source: &str, publish: exact_engine_interim::Publish) -> EngineUnderTest {
    open_session(source, publish, 7)
}

fn open_session(
    source: &str,
    publish: exact_engine_interim::Publish,
    session: u64,
) -> EngineUnderTest {
    open_plan(
        &contract::compile(source).unwrap().encode(),
        publish,
        session,
    )
}

fn open_plan(
    bytes: &[u8],
    publish: exact_engine_interim::Publish,
    session: u64,
) -> EngineUnderTest {
    let mut engine = prepared_plan(bytes, publish, session);
    engine.open("/").unwrap();
    engine
}

fn prepared_plan(
    bytes: &[u8],
    publish: exact_engine_interim::Publish,
    session: u64,
) -> EngineUnderTest {
    let mut engine = EngineUnderTest::from_captured_plan::<false>(
        bytes,
        session,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Linked(Links::ALL, publish),
    )
    .unwrap();
    engine.install_field_policy();
    engine
}

fn publish(engine: &mut EngineUnderTest, snapshot: &mut Snapshot) -> Revision {
    let revision = engine
        .take_revision()
        .unwrap()
        .expect("field answer publishes");
    snapshot.apply(&revision).unwrap();
    let h = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    revision
}

fn target(engine: &mut EngineUnderTest, snapshot: &Snapshot, id: &str) -> Target {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() }) else {
        panic!("missing {id}");
    };
    Target::new(
        snapshot.header.revision,
        node,
        snapshot.item(node).unwrap().node.generation,
    )
}

fn queue(engine: &mut EngineUnderTest, t: Target, event: Event) {
    let owner = engine.shown_identity();
    assert_eq!(
        engine.post_shown(owner, t.revision, t.generation, event),
        Verdict::Queued
    );
}

fn edit(engine: &mut EngineUnderTest, t: Target, text: &str) {
    queue(
        engine,
        t,
        Event::Text {
            node: t.node,
            text: text.into(),
        },
    );
}

const REWRITE: &str = r#"component App
  state draft = ""
  action edit(value: string)
    draft = value == "mixed" ? "MIXED" : value
  view
    input value=draft input=edit testId="field" aria-label="Draft"
"#;

#[path = "field_input/queued.rs"]
mod queued;
