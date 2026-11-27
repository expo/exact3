use exact_engine_api::*;
use exact_engine_interim::{
    checked_router, CapturedInputs, Interim, Linked, Links, DEFAULT_VIEWPORT, WALK,
};
use exact_scene::{Observed, Phase};

struct Measure;

impl Platform for Measure {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

pub fn run<const FIELD: bool>() {
    let path = std::env::args_os().nth(1).expect("supply a delivered plan");
    let plan = std::fs::read(path).unwrap();
    let mut links = Links::CORE;
    links.router = Some(checked_router);
    let mut engine = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
        &plan,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
        std::hint::black_box(Linked(links, WALK)),
    )
    .unwrap();
    if FIELD {
        engine.install_field_policy();
    }
    engine.open("/").unwrap();
    let shown = engine.take_revision().unwrap().unwrap();
    let h = shown.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let id = if FIELD { "field" } else { "home" };
    let Answered::Node(Some(node)) = engine.sync(Question::Find { test_id: id.into() }).unwrap()
    else {
        panic!("missing {id}");
    };
    let node_generation = shown
        .nodes
        .iter()
        .find(|row| row.node == node)
        .unwrap()
        .generation;
    let identity = engine.shown_identity();
    for kind in [Observed::Composition, Observed::Value] {
        let event = Event::Observed {
            record: Observation {
                session: h.session,
                revision: h.revision,
                generation: h.generation,
                node,
                node_generation,
                interaction: 1,
                kind: kind as u32,
                phase: Phase::Completed as u32,
                value_offset: 0,
                value_count: 1,
            },
            value: b"x".to_vec(),
        };
        let posted = if kind == Observed::Composition {
            engine.post_shown(identity, h.revision, node_generation, event)
        } else {
            engine.post(event)
        };
        assert_eq!(posted, Verdict::Queued);
        let result = engine.run();
        assert_eq!(
            result,
            if FIELD {
                Verdict::Accepted
            } else {
                Verdict::CommitRefused
            }
        );
    }
}
