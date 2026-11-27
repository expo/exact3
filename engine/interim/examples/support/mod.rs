use exact_engine_api::*;
use exact_engine_interim::{Interim, SelectedLinks, DEFAULT_VIEWPORT};

struct Measure;

impl StyledPlatform for Measure {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs[0].style.font_size;
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

pub fn engine(links: impl Into<SelectedLinks>) -> Interim {
    let path = std::env::args_os().nth(1).expect("supply a delivered plan");
    let plan = std::fs::read(path).unwrap();
    let links = std::hint::black_box(links.into());
    let mut engine = Interim::from_styled_plan_selected::<false>(
        &plan,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
        links,
    )
    .unwrap();
    engine.open("/").unwrap();
    engine
}

pub fn open(links: impl Into<SelectedLinks>) -> (Interim, Revision) {
    let mut engine = engine(links);
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    (engine, revision)
}

pub fn node(engine: &mut Interim, test_id: &str) -> u32 {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("missing {test_id}");
    };
    node
}

pub fn shown(revision: &Revision, node: u32, input: Event) -> Event {
    Event::Shown {
        revision: revision.header.revision,
        generation: revision
            .nodes
            .iter()
            .find(|row| row.node == node)
            .unwrap()
            .generation,
        input: Box::new(input),
    }
}

pub fn run(engine: &mut Interim, event: Event) -> Verdict {
    assert_eq!(engine.post(event), Verdict::Queued);
    engine.run()
}
