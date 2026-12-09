//! Notebook with its notes held in state, measured by the same styled platform and
//! constructed through `Calling::from_styled_plan_selected` over the same run-time registry
//! as the origin Notebook session (`engine/interim/tests/linking/origin_styled.rs`): a list
//! without seek and its feedback entry, and no router, seek, reply or request entry. The
//! drive is the origin Notebook's with no collection to serve; the session surface follows.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::{Links, StyleColumn};
use exact_engine_api::*;
use exact_plan::Plan;
use std::hint::black_box;

struct Styled;
impl StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(17., |run| run.style.font_size);
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn links() -> Links {
    exact_core_link::dynamic(StyleColumn::Web)
}

/// The file argument `n` names, or nothing.
#[inline(never)]
fn input(n: usize) -> Vec<u8> {
    std::env::args_os()
        .nth(n)
        .map_or_else(Vec::new, |path| std::fs::read(path).unwrap_or_default())
}

include!("notebook_surface.rs");

type Memory = CoreEngine;

fn present(engine: &mut Memory) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    }
}

fn node(engine: &mut Memory, test_id: &str) -> Node {
    let find = Question::Find {
        test_id: test_id.into(),
    };
    match engine.sync(find) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("find {test_id}: {other:?}"),
    }
}

fn press(engine: &mut Memory, test_id: &str) {
    let node = node(engine, test_id);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(engine);
}

fn main() {
    let plan = Plan::decode(&input(1)).unwrap();
    let inputs = HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(Styled),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::selected(plan, 7, inputs, black_box(links())).unwrap();
    engine.open("/").unwrap();
    present(&mut engine);
    let draft = node(&mut engine, "draft");
    let text = "a".into();
    let typed = engine.post(Event::Text { node: draft, text });
    assert_eq!(typed, Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(&mut engine);
    press(&mut engine, "add");
    press(&mut engine, "open-a");
    surface(&mut engine);
    let title = node(&mut engine, "title");
    println!("{:?}", engine.sync(Question::Text { node: title }));
}
