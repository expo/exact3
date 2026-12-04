//! The named differences (LLP 1190 C10): each on its shortest schedule, and what its witness
//! refuses.
use super::*;
use replies::seeds::{By, Moved, Scrolled};

const STARTUP: &str = "web-fixture/turn-startup/8/app";

fn subject<'a>(subjects: &'a [Subject], name: &str) -> &'a Subject {
    subjects.iter().find(|s| s.name == name).unwrap()
}

fn as_it_is(interim: Interim) -> Interim {
    interim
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

/// The column drift's shortest schedule is one press of the button whose test identifier
/// is `load-256`. The press and the checkpoint after it differ by it alone, as those of
/// `load-1024` do. 64 rows show none.
#[test]
fn the_column_drift_stands_on_one_press_of_load_256() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, STARTUP);
    let read = |id| {
        turns::alone_as(
            subject,
            &[DRIFT],
            &[Step::press(id)],
            &|core| core,
            &as_it_is,
        )
    };
    for (id, held) in [
        ("load-64", None),
        ("load-256", Some([1, 1, 0])),
        ("load-1024", Some([1, 1, 0])),
    ] {
        let reading = read(id);
        println!("named\t{STARTUP}\t{id}\t{:?}", reading.named);
        assert!(reading.findings.is_empty(), "{id}");
        let named = reading
            .named
            .get(DRIFT)
            .map(|&[turns, checkpoints, _]| [turns, checkpoints, 0]);
        assert_eq!(named, held, "{id}");
    }
    let none = turns::alone_as(subject, &[DRIFT], &[], &|core| core, &as_it_is);
    assert!(none.named.is_empty() && none.findings.is_empty());
}

/// A turn whose every difference is the column drift is excused, the schedule goes on
/// after it, and a defect on it is told: a second coordinate of a row; another node's y; a
/// row's y one unit off in the core; a row's y one step of binary32 off in the current
/// engine; a row's height. So is a core that errs on a turn whose residual is zero, where
/// no row drifts, and the same turn on a plan with no row.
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
    let (units, step) = (By::Units, By::Step);
    let seeds = [
        (
            "load-256",
            false,
            moved(true, 200, 'x', units(2)),
            "Press(\"load-256\") node 856 x: core",
        ),
        (
            "load-256",
            false,
            moved(false, 2, 'y', units(2)),
            "Resize(200x640@16) node 31 y: core",
        ),
        (
            "load-256",
            false,
            moved(true, 200, 'y', units(1)),
            "computed",
        ),
        ("load-256", true, moved(true, 200, 'y', step), "computed"),
        (
            "load-256",
            false,
            moved(true, 200, 'h', units(1)),
            "tall, computed",
        ),
        (
            "load-64",
            false,
            moved(true, 40, 'y', units(2)),
            "under 40 rows: core",
        ),
    ];
    let mut problems = Vec::new();
    for (id, reference, seed, expected) in seeds {
        // A seed acts on the first revision that carries its node: the press's, or the one
        // of the resize after it, which an excused press does not end the schedule before.
        let steps = [Step::press(id), Step::narrow()];
        let sound = turns::run_as(
            &subject.plan,
            &[DRIFT],
            "schedule",
            &steps,
            &|core| core,
            &as_it_is,
        );
        let sound = sound.judged.len();
        let fired = Rc::new(Cell::new(0));
        let seeded = |engine| Seeded::new(engine, Defect::Moved(seed), fired.clone());
        let reading = match reference {
            true => {
                let beside = |interim| Seeded::new(interim, Defect::Moved(seed), fired.clone());
                turns::alone_as(subject, &[DRIFT], &steps, &|core| core, &beside)
            }
            false => turns::alone_as(subject, &[DRIFT], &steps, &seeded, &as_it_is),
        };
        let found: Vec<_> = reading
            .findings
            .values()
            .map(|f| format!("{} {}", f.step, f.detail))
            .collect();
        println!("seed {seed:?}\t{id}\t{found:?}");
        let told = found.len() == 1 && found[0].contains(expected);
        let ended = reading.turns + reading.checkpoints[0] < sound;
        if !(fired.get() == 1 && told && ended) {
            problems.push(format!(
                "{seed:?} on {id}: fired {}, {found:?}, {:?}",
                fired.get(),
                reading.named
            ));
        }
    }
    let bare = turns::alone_as(
        subject,
        &[],
        &[Step::press("load-256")],
        &|core| core,
        &as_it_is,
    );
    let found: Vec<_> = bare.findings.values().map(|f| f.detail.clone()).collect();
    println!("no row\t{found:?}");
    if !(found.len() == 1 && found[0].contains("measured texts sum to")) {
        problems.push(format!("a plan with no row: {found:?}"));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The tabbed scroll's shortest schedule is the home list's scroll at boot, where the
/// router holds three tabs' visits and the home tab's is the selected one: the core takes
/// it and the current engine drops it. The turn differs by that alone.
#[test]
fn the_tabbed_scroll_stands_on_one_scroll() {
    let subjects = turns::subjects();
    for plan in scrolled::PLANS {
        let subject = subject(&subjects, plan);
        let read = |rows: &[&'static str], steps: &[Step]| {
            turns::alone_as(subject, rows, steps, &|core| core, &as_it_is)
        };
        let one = read(&[SCROLL], &[Step::Scroll(0)]);
        assert!(one.findings.is_empty());
        assert_eq!(one.named.get(SCROLL), Some(&[1, 0, 1]), "{plan}");
        let rowless = read(&[], &[Step::Scroll(0)]);
        let found: Vec<_> = rowless
            .findings
            .values()
            .map(|f| f.detail.clone())
            .collect();
        assert!(
            found.len() == 1
                && found[0].contains("(Queued, Accepted)")
                && found[0].contains("(Queued, Dropped)"),
            "{plan}: {found:?}"
        );
    }
}

/// The scroll witness requires each engine's answer to be its own rule's and its own
/// scene's, and compares everything else of the turn: a core that drops the scroll, one
/// that settles a unit past its end, with and without a revision held, a URL that is
/// another, and a current engine that takes it.
#[test]
fn the_tabbed_scroll_refuses_what_its_rules_do_not_give() {
    let subjects = turns::subjects();
    let subject = subject(&subjects, scrolled::PLANS[1]);
    let held = || vec![Step::held(), Step::press("load-64"), Step::Scroll(0)];
    let plain = || vec![Step::press("load-64"), Step::Scroll(0)];
    let seeds = [
        (
            "core",
            Scrolled::Refused,
            plain(),
            "computed (Queued, Accepted) and (Queued, Dropped)",
        ),
        ("core", Scrolled::Past, plain(), "engine 0 settled"),
        ("core", Scrolled::Past, held(), "the scene gives"),
        (
            "core",
            Scrolled::Elsewhere,
            plain(),
            "URL: core \"/elsewhere\"",
        ),
        (
            "current",
            Scrolled::Taken,
            plain(),
            "computed (Queued, Accepted) and (Queued, Dropped)",
        ),
    ];
    let mut problems = Vec::new();
    for (engine, seed, steps, expected) in seeds {
        let rows = [DRIFT, SCROLL];
        let sound = turns::alone_as(subject, &rows, &steps, &|core| core, &as_it_is);
        assert!(
            sound.findings.is_empty() && sound.named.contains_key(SCROLL),
            "{steps:?}"
        );
        let fired = Rc::new(Cell::new(0));
        let defect = Defect::Scrolled(seed);
        let reading = match engine {
            "core" => {
                let core = |core| Seeded::new(core, defect, fired.clone());
                turns::alone_as(subject, &rows, &steps, &core, &as_it_is)
            }
            _ => {
                let beside = |interim| Seeded::new(interim, defect, fired.clone());
                turns::alone_as(subject, &rows, &steps, &|core| core, &beside)
            }
        };
        let found: Vec<_> = reading
            .findings
            .values()
            .map(|f| f.detail.clone())
            .collect();
        println!(
            "seed {engine} {seed:?}\t{}\t{found:?}",
            turns::spelt(&steps)
        );
        if !(fired.get() > 0 && found.iter().any(|f| f.contains(expected))) {
            problems.push(format!(
                "{engine} {seed:?}: fired {}, {found:?}",
                fired.get()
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
