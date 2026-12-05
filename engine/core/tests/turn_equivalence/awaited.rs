//! The named differences (LLP 1190 C10): each on its shortest schedule, and what its witness
//! refuses.
use super::*;
use replies::seeds::{By, Moved, Scrolled};

const STARTUP: &str = "web-fixture/turn-startup/8/app";

fn subject<'a>(subjects: &'a [Subject], name: &str) -> &'a Subject {
    subjects.iter().find(|s| s.name == name).unwrap()
}

fn as_it_is(engine: CoreEngine) -> CoreEngine {
    engine
}

/// Each row a plan may show is an awaited row of the admission record.
#[test]
fn each_named_difference_is_an_awaited_row() {
    let recorded = include_str!("../../../core-plan/tests/awaited.tsv");
    for (plan, row, _) in AWAITED {
        let held = recorded
            .lines()
            .any(|line| line.split('\t').next() == Some(*row));
        assert!(held, "{plan}: {row} is no row of awaited.tsv");
    }
}

#[test]
fn the_column_drift_stands_on_one_press_of_load_256() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, STARTUP);
    for id in ["load-64", "load-256", "load-1024"] {
        let reading = turns::alone_as(subject, &[], &[Step::press(id)], &|core| core, &as_it_is);
        assert!(reading.findings.is_empty(), "{id}: {:?}", reading.findings);
        assert!(reading.named.is_empty(), "{id}: {:?}", reading.named);
    }
    let none = turns::alone_as(subject, &[], &[], &|core| core, &as_it_is);
    assert!(none.named.is_empty() && none.findings.is_empty());
}

#[test]
fn the_column_drift_refuses_what_its_arithmetic_does_not_give() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, STARTUP);
    let moved = |row, nth, field, by| Moved {
        row,
        nth,
        field,
        by,
    };
    let units = By::Units;
    let seeds = [
        ("load-256", false, moved(true, 200, 'x', units(2))),
        ("load-256", false, moved(false, 2, 'y', units(2))),
        ("load-256", false, moved(true, 200, 'y', units(2))),
        ("load-256", true, moved(true, 200, 'y', units(2))),
        ("load-256", false, moved(true, 200, 'h', units(2))),
        ("load-64", false, moved(true, 40, 'y', units(2))),
    ];
    let mut problems = Vec::new();
    for (id, reference, seed) in seeds {
        let steps = [Step::press(id), Step::narrow()];
        let fired = Rc::new(Cell::new(0));
        let seeded = |engine| Seeded::new(engine, Defect::Moved(seed), fired.clone());
        let reading = match reference {
            true => {
                let beside = |engine| Seeded::new(engine, Defect::Moved(seed), fired.clone());
                turns::alone_as(subject, &[], &steps, &|core| core, &beside)
            }
            false => turns::alone_as(subject, &[], &steps, &seeded, &as_it_is),
        };
        if !(fired.get() == 1 && !reading.findings.is_empty()) {
            problems.push(format!(
                "{seed:?} on {id}: fired {}, findings {:?}",
                fired.get(),
                reading.findings.keys().collect::<Vec<_>>()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_tabbed_scroll_stands_on_one_scroll() {
    let subjects = turns::subjects();
    for plan in scrolled::PLANS {
        let subject = subject(&subjects, plan);
        let one = turns::alone_as(subject, &[], &[Step::Scroll(0)], &|core| core, &as_it_is);
        assert!(one.findings.is_empty(), "{plan}: {:?}", one.findings);
        assert!(one.named.is_empty(), "{plan}: {:?}", one.named);
    }
}

/// The schedule of a scroll whose revision the host holds, and a later layout behind it: 64
/// rows held, the list scrolled to their end, and 256 rows loaded before the host
/// acknowledges the 64.
fn held_scroll() -> Vec<Step> {
    vec![
        Step::held(),
        Step::press("load-64"),
        Step::Scroll(0),
        Step::press("load-256"),
    ]
}

/// The end of the core's list after a press, as a host whose revisions are all presented
/// reads it of its scene.
fn end_after(plan: &Plan, id: &'static str) -> f64 {
    let steps = [Step::press(id)];
    let pair = turns::run_as(plan, &[], "end", &steps, &|core| core, &as_it_is);
    pair.end()
}

/// A held scroll is judged by its own turn's layout: the end of 64 rows, whatever is loaded
/// before the host acknowledges them.
#[test]
fn a_held_scroll_is_judged_by_its_own_turns_layout() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, scrolled::PLANS[1]);
    let read = turns::alone_as(subject, &[], &held_scroll(), &|core| core, &as_it_is);
    let found: Vec<_> = read.findings.values().map(|f| &f.detail).collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_tabbed_scroll_refuses_what_its_rules_do_not_give() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, scrolled::PLANS[1]);
    let held = || vec![Step::held(), Step::press("load-64"), Step::Scroll(0)];
    let behind = || {
        vec![
            Step::HoldFirst,
            Step::press("load-64"),
            Step::press("load-256"),
            Step::Scroll(0),
        ]
    };
    let plain = || vec![Step::press("load-64"), Step::Scroll(0)];
    let later = end_after(&subject.plan, "load-256");
    assert!(later > end_after(&subject.plan, "load-64"));
    let seeds = [
        ("core", Scrolled::Refused, plain()),
        ("core", Scrolled::Past, plain()),
        ("core", Scrolled::Past, held()),
        ("core", Scrolled::Later(later), held_scroll()),
        ("core", Scrolled::Past, behind()),
        ("core", Scrolled::Another, plain()),
        ("core", Scrolled::Unasked, plain()),
        ("core", Scrolled::Elsewhere, plain()),
    ];
    let mut problems = Vec::new();
    for (engine, seed, steps) in seeds {
        let sound = turns::alone_as(subject, &[], &steps, &|core| core, &as_it_is);
        if !sound.findings.is_empty() {
            problems.push(format!("{steps:?} unseeded: {:?}", sound.findings));
        }
        let fired = Rc::new(Cell::new(0));
        let defect = Defect::Scrolled(seed);
        let core = |core| Seeded::new(core, defect, fired.clone());
        let reading = turns::alone_as(subject, &[], &steps, &core, &as_it_is);
        if !(fired.get() > 0 && !reading.findings.is_empty()) {
            problems.push(format!(
                "{engine} {seed:?}: fired {}, findings {:?}",
                fired.get(),
                reading.findings.keys().collect::<Vec<_>>()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A routed page over a list: its pushed page covers the list, and both engines drop a
/// scroll of it.
const COVERED: &str = "routes nav\n  home \"/\"\n  item \"/item/:id\"\n  notfound\ncomponent App\n  action open\n    nav = push(nav, \"/item/1\")\n  view\n    main navigationKey=`${top(nav).id}`\n      button press=open testId=\"open\"\n        text \"open\"\n      for e in stack(nav) key=e.id\n        column navigationKey=`${e.id}`\n          if e.name == \"home\"\n            list height=40 overflow-y=\"auto\" testId=\"rows\"\n              text \"row\"\n";

/// A dropped scroll is checkpointed as a taken one is. A core that drops the scroll and
/// records a position for it, or shows another URL, differs.
#[test]
fn a_dropped_scroll_is_compared_whole() {
    let plan = Plan::decode(&contract::compile(COVERED).unwrap().encode()).unwrap();
    let probe = |defect: Option<Scrolled>| {
        let fired = Rc::new(Cell::new(0));
        let engine = CoreEngine::new(&plan, 7, measured()).unwrap();
        let defect = Defect::Scrolled(defect.unwrap_or(Scrolled::Refused));
        let mut core = Host::new(Seeded::new(engine, defect, fired.clone()), &plan);
        let (_, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        let node =
            |host: &mut dyn FnMut(Question) -> Result<Answered, Verdict>, id: &str| match host(
                Question::Find { test_id: id.into() },
            ) {
                Ok(Answered::Node(Some(node))) => node,
                other => panic!("{id}: {other:?}"),
            };
        let press = [
            node(&mut |q| core.engine.sync(q), "open"),
            node(&mut |q| interim.engine.sync(q), "open"),
        ];
        let list = [
            node(&mut |q| core.engine.sync(q), "rows"),
            node(&mut |q| interim.engine.sync(q), "rows"),
        ];
        core.send(Event::Press { node: press[0] });
        interim.send(Event::Press { node: press[1] });
        run.checkpoint("press", &mut core, &mut interim);
        assert!(
            run.other.is_none() && interim.scene.inert(list[1]),
            "{:?}",
            run.other
        );
        let before = run.given.len();
        compare_scroll(&mut run, "rows", list[0], list[1], &mut core, &mut interim);
        (run.other, run.given.len() - before, fired.get())
    };
    let (found, checkpoints, _) = probe(None);
    assert_eq!(
        (found, checkpoints),
        (None, 2),
        "each dropped scroll has its checkpoint"
    );
    for (seed, expected) in [
        (
            Scrolled::Placed,
            "core published a settled scroll position: true",
        ),
        (Scrolled::Elsewhere, "URL: core \"/elsewhere\""),
        (
            Scrolled::Taken,
            "scroll verdicts: core (Queued, Accepted), interim (Queued, Dropped)",
        ),
    ] {
        let (found, _, fired) = probe(Some(seed));
        println!("seed {seed:?}\t{found:?}");
        assert!(
            fired > 0 && found.clone().is_some_and(|f| f.contains(expected)),
            "{seed:?}: {found:?}"
        );
    }
}
