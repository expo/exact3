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
fn host(plan: &Plan) -> (Host, Rc<Cell<f64>>) {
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
    let now = |e: &CoreEngine| e.session.as_ref().unwrap().now();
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

/// A tab whose stack takes a pushed page, each entry a panel, and a list in the first.
const STACKED: &str = "routes nav\n  tab home \"/\"\n    item \"/item/:id\"\n  notfound\ncomponent App\n  state n = 0\n  action more\n    n = n + 1\n  action open\n    nav = push(nav, \"/item/1\")\n  view\n    main navigationKey=`${top(nav).id}`\n      button press=more testId=\"more\"\n        text `${n}`\n      button press=open testId=\"open\"\n        text \"open\"\n      for t in nav.tabs key=t.name\n        for e in t.stack key=e.id\n          column navigationKey=`${e.id}`\n            if e.name == \"home\"\n              list height=40 overflow-y=\"auto\" testId=\"rows\"\n                text \"row\"\n";

/// A scroll is judged by the live route, as the current engine judges it by its kernel's:
/// while a presented revision is unacknowledged a pushed page covers the list under it,
/// which the presented scene still shows live, and a scroll there is dropped; a page
/// popped the same way uncovers the list, and a scroll there is taken. Seed: judged by
/// the presented scene, each answer is the other.
#[test]
fn a_scroll_is_judged_by_the_route_and_not_by_the_presented_scene() {
    let plan = contract::compile(STACKED).unwrap();
    let run = |seed: Seed| {
        let (mut h, _) = host(&plan);
        h.engine.seed = seed;
        let mut verdicts = vec![h.apply(&Op::Scroll("rows"))];
        // A revision taken and not acknowledged: what follows waits behind it.
        h.apply(&Op::Press("more"));
        assert!(h.apply(&Op::Take).starts_with("taken"));
        h.apply(&Op::Press("open"));
        verdicts.push(h.apply(&Op::Scroll("rows")));
        // The pushed page presented, and the same held beside its pop.
        h.apply(&Op::Present);
        assert!(h.apply(&Op::Present).starts_with("taken"));
        verdicts.push(h.apply(&Op::Scroll("rows")));
        h.apply(&Op::Press("more"));
        assert!(h.apply(&Op::Take).starts_with("taken"));
        h.apply(&Op::Back);
        verdicts.push(h.apply(&Op::Scroll("rows")));
        verdicts
    };
    let (taken, dropped) = ("(Queued, Accepted)", "(Queued, Dropped)");
    assert_eq!(run(Seed::None), [taken, dropped, dropped, taken]);
    assert_eq!(run(Seed::PresentedScroll), [taken, taken, dropped, dropped]);
}

/// A tab for each of two lists, whose panels share an outlet: the visits of both are
/// retained, and the home tab's stack takes a pushed page.
const TABBED: &str = "routes nav\n  tab home \"/\"\n    item \"/item/:id\"\n  tab away \"/away\"\n  notfound\ncomponent App\n  state n = 0\n  action more\n    n = n + 1\n  action open\n    nav = push(nav, \"/item/1\")\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${top(nav).id}`\n      button press=more testId=\"more\"\n        text `${n}`\n      button press=open testId=\"open\"\n        text \"open\"\n      button press=pick(\"home\") testId=\"home\"\n        text \"home\"\n      button press=pick(\"away\") testId=\"away\"\n        text \"away\"\n      for t in nav.tabs key=t.name\n        for e in t.stack key=e.id\n          column navigationKey=`${e.id}`\n            if e.name == \"home\"\n              list height=40 overflow-y=\"auto\" testId=\"first\"\n                text \"row\"\n            if e.name == \"away\"\n              list height=40 overflow-y=\"auto\" testId=\"second\"\n                text \"row\"\n";

/// A scroll is judged by the selected tab's stack and its top. With a list in each of two
/// retained panels of one outlet, the selected panel's list alone takes a scroll, whichever
/// of them was visited last: after each tab switch, and after a push and Back, in the
/// presented scene and while a revision is held. Seed: judged by the visits of both tabs
/// in one order, the last visited panel's list takes every scroll and the first none.
#[test]
fn a_scroll_is_judged_by_the_selected_tabs_stack() {
    let plan = contract::compile(TABBED).unwrap();
    let (taken, dropped) = ("(Queued, Accepted)", "(Queued, Dropped)");
    let run = |seed: Seed, held: bool| {
        let (mut h, _) = host(&plan);
        h.engine.seed = seed;
        let mut verdicts = Vec::new();
        // Both panels are seeded: the second tab is visited and the first selected again.
        h.apply(&Op::Press("away"));
        h.apply(&Op::Present);
        let mut turn = |op: Op| {
            if held {
                // A revision taken and not acknowledged: the turn waits behind it.
                h.apply(&Op::Press("more"));
                assert!(h.apply(&Op::Take).starts_with("taken"));
            }
            h.apply(&op);
            if !held {
                while h.apply(&Op::Present).starts_with("taken") {}
            }
            let both = ["first", "second"].map(|list| h.apply(&Op::Scroll(list)));
            while h.apply(&Op::Present).starts_with("taken") {}
            verdicts.push(both);
        };
        turn(Op::Press("home"));
        turn(Op::Press("away"));
        turn(Op::Press("home"));
        turn(Op::Press("open"));
        turn(Op::Back);
        verdicts
    };
    let first = [taken, dropped].map(String::from);
    let second = [dropped, taken].map(String::from);
    let neither = [dropped, dropped].map(String::from);
    let sound = [&first, &second, &first, &neither, &first].map(Clone::clone);
    for held in [false, true] {
        assert_eq!(run(Seed::None, held), sound, "held {held}");
        // The native catalogue presents the selected stack, and has no other rule to seed.
        if !cfg!(exact_native) {
            assert_ne!(run(Seed::FlatTabs, held), sound, "seed, held {held}");
        }
    }
    if cfg!(exact_native) {
        return;
    }
    let flat = [&second, &second, &second, &second, &second].map(Clone::clone);
    assert_eq!(
        run(Seed::FlatTabs, false),
        flat,
        "the visits of both tabs in one order"
    );
}

/// A page of two panels under one back action, the second with a list, each keyed by the
/// first visit's number while its state is set and by none while it is not.
const KEYED: &str = "routes nav\n  home \"/\"\n    item \"/item/:id\"\n  notfound\ncomponent App\n  state a = false\n  state b = false\n  action open\n    nav = push(nav, \"/item/1\")\n  action first\n    a = !a\n  action second\n    b = !b\n  view\n    main navigationBack=\"back\"\n      button press=open testId=\"open\"\n        text \"open\"\n      button press=first testId=\"first\"\n        text \"first\"\n      button press=second testId=\"second\"\n        text \"second\"\n      column navigationKey=(b ? \"0\" : \"9\")\n        text \"row\"\n      column navigationKey=(a ? \"0\" : \"9\")\n        list height=40 overflow-y=\"auto\" testId=\"rows\"\n          text \"row\"\n";

/// Kept coverage is read again when a revision is taken. The list's panel takes the first
/// visit's key under two published pages: in the first it is that visit's entry, which a
/// second visit covers, and in the second another panel is, which stands before it.
#[test]
fn coverage_is_forgotten_when_a_revision_is_taken() {
    let plan = contract::compile(KEYED).unwrap();
    let (mut h, _) = host(&plan);
    h.engine.coverage = Some(Default::default()).into();
    h.apply(&Op::Press("open"));
    while h.apply(&Op::Present).starts_with("taken") {}
    let settle = |h: &mut Host| while h.apply(&Op::Present).starts_with("taken") {};
    let scroll = |h: &mut Host| h.apply(&Op::Scroll("rows"));
    h.apply(&Op::Press("first"));
    let before = scroll(&mut h);
    settle(&mut h);
    // The list's panel gives the key up, the other takes it, and it takes it again.
    for step in ["first", "second"] {
        h.apply(&Op::Press(step));
        settle(&mut h);
    }
    h.apply(&Op::Press("first"));
    let after = scroll(&mut h);
    let (checked, found) = h.engine.coverage.take().unwrap();
    assert!(checked == 2 && found.is_empty(), "{found:?}");
    // The portable rule covers the first page's and not the second's.
    if !cfg!(exact_native) {
        assert_eq!(
            [&*before, &*after],
            ["(Queued, Dropped)", "(Queued, Accepted)"]
        );
    }
}

/// A routed plan whose edits reach every row coverage is read from: a panel mounted and
/// unmounted, one keyed by a state, a list of panels reordered, and edits of nothing else.
const CHANGING: &str = "routes nav\n  tab home \"/\"\n    item \"/item/:id\"\n  tab away \"/away\"\n  notfound\ncomponent App\n  state n = 0\n  state shown = true\n  state flipped = false\n  action more\n    n = n + 1\n  action hide\n    shown = !shown\n  action flip\n    flipped = !flipped\n  action open\n    nav = push(nav, \"/item/1\")\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${top(nav).id}`\n      button press=more testId=\"more\"\n        text `${n}`\n      button press=hide testId=\"hide\"\n        text \"hide\"\n      button press=flip testId=\"flip\"\n        text \"flip\"\n      button press=open testId=\"open\"\n        text \"open\"\n      button press=pick(\"home\") testId=\"home\"\n        text \"home\"\n      button press=pick(\"away\") testId=\"away\"\n        text \"away\"\n      for t in (flipped ? nav.tabs.slice(1) : nav.tabs) key=t.name\n        for e in t.stack key=e.id\n          if shown or e.name != \"item\"\n            column navigationKey=`${flipped and n % 2 == 0 ? top(nav).id : e.id}`\n              if e.name == \"home\"\n                list height=40 overflow-y=\"auto\" testId=\"first\"\n                  text `${n}`\n              if e.name == \"away\"\n                list height=40 overflow-y=\"auto\" testId=\"second\"\n                  text \"row\"\n";

/// The kept coverage is the live scene's. Through generated edits, navigations, tab
/// switches and held, refused and presented revisions, every scroll's answer is compared
/// with a projection made for it alone. Seed: a scroll that reads nothing of the rows a
/// waiting change moves answers otherwise.
#[test]
fn kept_coverage_is_the_live_scenes() {
    let (checked, dropped, projected, found) = coverage_found(Seed::None);
    println!("{checked} answers checked, {dropped} dropped, {projected} projections kept");
    assert!(found.is_empty(), "{found:?}");
    assert!(checked > 2_000 && dropped > 500 && projected > 100);
    let (.., found) = coverage_found(Seed::BlindCoverage);
    println!("{} answers of the seed differ", found.len());
    assert!(!found.is_empty());
}

fn coverage_found(defect: Seed) -> (usize, usize, usize, Vec<String>) {
    let plan = contract::compile(CHANGING).unwrap_or_else(|e| panic!("{e:?}"));
    let (mut checked, mut projected, mut dropped) = (0, 0, 0);
    let mut differing = Vec::new();
    for seed in 1..=200u64 {
        let (mut h, _) = host(&plan);
        h.engine.seed = defect;
        h.engine.coverage = Some(Default::default()).into();
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut steps = Vec::new();
        for _ in 0..60 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let op = match state % 17 {
                0 | 1 => Op::Press("more"),
                2 => Op::Press("hide"),
                3 => Op::Press("flip"),
                4 | 5 => Op::Press("open"),
                6 => Op::Press("home"),
                7 => Op::Press("away"),
                8 => Op::Back,
                9 | 10 => Op::Take,
                11 => Op::Present,
                12 if h.last.is_some() => Op::Refuse,
                13 | 14 => Op::Scroll("first"),
                _ => Op::Scroll("second"),
            };
            if let Op::Scroll(id) | Op::Press(id) = op {
                let found = h.engine.sync(Question::Find { test_id: id.into() });
                if !matches!(found, Ok(Answered::Node(Some(_)))) {
                    continue;
                }
            }
            steps.push(format!("{op:?}"));
            let before = h.engine.covered.is_held();
            let said = h.apply(&op);
            if let Op::Scroll(_) = op {
                dropped += usize::from(said.contains("Dropped"));
                projected += usize::from(!before && h.engine.covered.is_held());
            }
        }
        let (count, found) = h.engine.coverage.take().unwrap();
        checked += count;
        differing.extend(found.into_iter().map(|f| format!("{seed}: {f} {steps:?}")));
    }
    (checked, dropped, projected, differing)
}
