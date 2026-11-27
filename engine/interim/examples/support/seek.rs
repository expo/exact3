#[path = "mod.rs"]
mod host;

use exact_engine_api::{Acknowledgement, Answered, Engine, Event, Question, Verdict};
use exact_engine_interim::{Linked, Links, RECEIPTS};

#[inline(always)]
pub fn run(lists: &'static exact_runner::ListLinks, seek: bool) {
    let mut links = Links::CORE;
    links.lists = Some(lists);
    let (mut engine, initial) = host::open(Linked(links, RECEIPTS));
    let button = host::node(&mut engine, "go");
    let input = host::shown(&initial, button, Event::Press { node: button });
    assert_eq!(host::run(&mut engine, input), Verdict::Accepted);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["1"]);
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
    }
    assert_eq!(
        matches!(
            engine.sync(Question::Find {
                test_id: "last".into()
            }),
            Ok(Answered::Node(Some(_)))
        ),
        seek,
        "the action mounts the last row only when it seeks"
    );
}
