//! The router's turns on the core: every input is a turn, with its own clock reading and
//! its own diagnostic, and a cold open the location table refuses installs nothing.
use super::*;
use crate::failure_tests::{Host, Op};
use std::{cell::Cell, rc::Rc};

/// A table with a parameter and a notfound row, and a text whose input writes the router.
const TYPED: &str = "routes nav\n  home \"/\"\n  item \"/item/:id\"\n  notfound\ncomponent App\n  state n = 0\n  action follow(url: string)\n    nav = go(nav, url)\n  action done\n    n = n + 1\n  view\n    column\n      text top(nav).url testId=\"url\"\n      text \"follow\" input=follow testId=\"follow\"\n";

/// [`TYPED`] with a native field whose input writes the router.
#[cfg(exact_native)]
const FIELD: &str = "routes nav\n  home \"/\"\n  item \"/item/:id\"\n  notfound\ncomponent App\n  state n = 0\n  action follow(url: string)\n    nav = go(nav, url)\n  action done\n    n = n + 1\n  view\n    column\n      text top(nav).url testId=\"url\"\n      input input=follow submit=done aria-label=\"Location\" testId=\"field\"\n";

/// An engine on `plan`, opened at `/` and presented, whose clock reads ten past its
/// last reading each time it is read, and that last reading.
fn host(plan: &Plan) -> (Host<'_>, Rc<Cell<f64>>) {
    let mut h = Host::new(plan);
    h.engine.open("/").unwrap();
    h.apply(&Op::Present);
    let last = Rc::new(Cell::new(0.));
    let clock = last.clone();
    h.engine.live_clock(Box::new(move || {
        clock.set(clock.get() + 10.);
        clock.get()
    }));
    (h, last)
}

/// Two completed value observations of one displayed field, the first a location the table
/// refuses and the second one it opens, are two turns (three with launch), and each reads
/// the clock itself: the second commits at a reading later than any the first took.
#[cfg(exact_native)]
#[test]
fn two_field_values_are_two_turns_each_with_its_own_clock() {
    use exact_scene::{Observed, Phase};
    let plan = contract::compile(FIELD).unwrap();
    let (mut h, last) = host(&plan);
    let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("missing field")
    };
    let head = h.scene.header;
    let generation = h.scene.item(node).unwrap().node.generation;
    let observe = |text: &str| {
        let mut record = Observation::new(
            head.session,
            head.revision,
            head.generation,
            node,
            generation,
            1,
            Observed::Value as u32,
            Phase::Completed as u32,
        );
        record.value_count = text.len() as u32;
        Event::Observed {
            record,
            value: text.as_bytes().to_vec(),
        }
    };
    let now = |e: &CoreEngine<'_>| e.session.as_ref().unwrap().now();
    let first = (h.engine.post(observe("/item/1#x")), h.engine.run());
    assert_eq!(first, (Verdict::Queued, Verdict::CommitRefused));
    assert_eq!(now(&h.engine), 0., "a refused turn keeps the time");
    let sampled = last.get();
    assert!(sampled > 0., "the refused turn read the clock");
    let second = (h.engine.post(observe("/item/222")), h.engine.run());
    assert_eq!(second, (Verdict::Queued, Verdict::Accepted));
    let turns = &h.engine.turns;
    let verdicts: Vec<_> = turns.iter().map(|t| (t.index, t.verdict)).collect();
    assert_eq!(
        verdicts,
        [
            (0, Verdict::Accepted),
            (1, Verdict::CommitRefused),
            (2, Verdict::Accepted)
        ]
    );
    assert!(
        now(&h.engine) > sampled,
        "the second input commits at {}, a reading the first took",
        now(&h.engine)
    );
    assert_eq!(h.engine.url, "/item/222");
}

/// A refused input posted a hundred times is a hundred turns, each with its own
/// diagnostic; a later input that commits is a turn of its own and leaves the earlier
/// diagnostics where they were.
#[test]
fn a_hundred_refused_repeats_are_a_hundred_turns_each_with_its_diagnostic() {
    let plan = contract::compile(TYPED).unwrap();
    let (mut h, _) = host(&plan);
    let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
        test_id: "follow".into(),
    }) else {
        panic!("missing field")
    };
    let mut type_ = |text: &str| {
        let event = Event::Text {
            node,
            text: text.into(),
        };
        (h.engine.post(event), h.engine.run()).1
    };
    for _ in 0..100 {
        assert_eq!(type_("/item/1#x"), Verdict::CommitRefused);
    }
    assert_eq!(type_("/item/1"), Verdict::Accepted);
    let e = &h.engine;
    assert_eq!(
        e.turns.len(),
        102,
        "launch, a hundred refusals and the commit"
    );
    for (i, turn) in e.turns.iter().enumerate() {
        assert_eq!(turn.index, i as u64);
    }
    let refused: Vec<u64> = (0..102)
        .filter(|i| e.action_refusal(*i).is_some())
        .collect();
    assert_eq!(
        refused,
        (1..=100).collect::<Vec<_>>(),
        "one diagnostic a refused turn"
    );
    assert_eq!(e.refused.len(), 100);
    assert_eq!(e.url, "/item/1");
}

/// A cold open at a location whose notfound spelling names a declared row with a parameter
/// the table refuses is refused, and installs no session: the host is never told an empty
/// URL.
#[test]
fn a_cold_open_whose_fallback_reopens_to_a_refusal_is_refused() {
    let plan = contract::compile(TYPED).unwrap();
    let mut h = Host::new(&plan);
    let opened = h.engine.open("/missing/../item/%2F");
    assert!(opened.is_err(), "{opened:?}");
    assert!(h.engine.session.is_none(), "no session is installed");
    assert_eq!(h.engine.url(), "");
    assert_eq!(h.engine.open("/").as_deref(), Ok("/"));
}
