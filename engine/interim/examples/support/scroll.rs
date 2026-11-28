use exact_engine_api::{
    Acknowledgement, Answered, Cause, Engine, Event, Metrics, Platform, Question, ScrollMotion,
    Verdict,
};
use exact_engine_interim::{
    Calling, Declared, Linked, Links, ListFeedbackEntry, ReplyEntry, SeekDriver, SelectedLinks,
    DEFAULT_VIEWPORT, RECEIPTS,
};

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

#[inline(always)]
pub fn run(
    links: Links,
    reply: Option<ReplyEntry<Declared>>,
    seek: Option<SeekDriver<Declared>>,
    lists: Option<ListFeedbackEntry<Declared>>,
) {
    let path = std::env::args_os().nth(1).expect("supply a delivered plan");
    let plan = std::fs::read(path).unwrap();
    // A device host fills its registry at run time: the links are opaque to the constructor, so
    // an entry it derived from them would be linked into every product.
    let links = std::hint::black_box(SelectedLinks::from_registry(
        std::hint::black_box(Linked(links, RECEIPTS)),
        reply,
        seek,
        lists,
    ));
    let mut engine =
        Calling::from_plan_selected::<true>(&plan, 7, Box::new(Measure), DEFAULT_VIEWPORT, links)
            .unwrap();
    engine.open("/").unwrap();
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "scroller".into(),
    }) else {
        panic!("missing scroller");
    };
    for motion in [ScrollMotion::Offset(20.), ScrollMotion::By(0.)] {
        assert_eq!(
            engine.post(Event::Scroll {
                node,
                motion,
                position: None
            }),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let Some(Cause::Event(Event::Scroll {
            position: Some(position),
            ..
        })) = engine.latest_turn_cause()
        else {
            panic!("missing committed scroll position");
        };
        assert_eq!(position.offset, 20.);
    }
}
