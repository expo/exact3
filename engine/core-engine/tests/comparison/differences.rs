//! Admitted shapes the core lays out unlike the current engine, and a reply it takes unlike
//! it, each recorded by its key in `engine/core-plan/tests/awaited.tsv` (LLP 1190 C10): a
//! core product's geometry is judged against the pinned browser through the LLP 1186
//! solvers, and a difference from the current engine is recorded, not refused. Each case
//! pins the core's present frame for the node at `path`, or its verdicts, so that a change
//! to it is seen; the current engine's is printed beside it and not asserted, since that
//! engine is not this record's to hold still.
//!
//! Each of five is a text whose size is off the 1/64 grid: its width is raised to the
//! unit, its height rounded to it, and a line within a unit of its offer fits. The sixth
//! is a column long enough that the current engine's running sum in binary32 leaves the
//! sum of its own texts' heights by half a unit, which its own test shows. Four more
//! shapes were recorded before the core asked the solvers (a percentage padding on a
//! column from its insets, a box whose only content is padding, a hidden child of a
//! button box and a native button in a fitted column); the solvers lay each out as the
//! current engine does, and the generated families hold them.
use super::*;

/// One recorded difference: its key, its plan, and the core's frame at each pinned path.
struct Difference {
    key: &'static str,
    source: String,
    pins: Vec<(Vec<usize>, [f32; 4])>,
}

fn app(view: &str) -> String {
    format!("component App\n  state on = false\n  action toggle\n    on = not on\n  view\n{view}")
}

fn differences() -> Vec<Difference> {
    vec![
        Difference {
            key: "layout.difference.text-own-width",
            source: app("    row width=100\n      text \"xxxxxxx\" font-size=9\n"),
            pins: vec![(vec![0, 0], [0.0, 0.0, 37.8125, 10.796875])],
        },
        Difference {
            key: "layout.difference.nested-text-width",
            source: app(
                "    row width=100\n      view width=28.796875\n        text \"xxx\" font-size=16\n",
            ),
            pins: vec![(vec![0, 0, 0], [0.0, 0.0, 28.796875, 19.203125])],
        },
        Difference {
            key: "layout.difference.rounded-row-sum",
            source: app(
                "    column\n      row width=59.765625 font-size=15.625 flex-wrap=\"wrap\"\n        text \"xxx\" font-size=\"1.0625em\"\n        text \"xxx\" font-size=\"1.0625em\"\n      row width=59.765625 font-size=15.625\n        text \"xxx\" font-size=\"1.0625em\"\n        text \"xxx\" font-size=\"1.0625em\"\n",
            ),
            pins: vec![
                (vec![0, 0, 1], [0.0, 19.921875, 29.890625, 19.921875]),
                (vec![0, 1, 0], [0.0, 0.0, 29.890625, 19.921875]),
                (vec![0, 1, 1], [29.890625, 0.0, 29.875, 19.921875]),
            ],
        },
        Difference {
            key: "layout.difference.rounded-column-sum",
            source: app(&format!(
                "    view width=320 height=189.9375\n      column position=\"absolute\" inset=0 gap=1\n{}        view height=20 padding=2\n",
                "        text \"x\" font-size=13 flex-shrink=0\n".repeat(10)
            )),
            pins: vec![(vec![0, 0, 10], [0.0, 165.9375, 320.0, 24.0])],
        },
        Difference {
            key: "layout.difference.padded-text-width",
            source: app(
                "    column width=36.796875\n      row\n        text \"xxx\" font-size=16 padding=4\n",
            ),
            pins: vec![(vec![0, 0, 0], [0.0, 0.0, 36.796875, 27.203125])],
        },
        Difference {
            key: DRIFT,
            source: long_column(DRIFT_ROWS),
            pins: vec![(vec![0, DRIFT_ROWS], [0.0, 7374.0, 320.0, 4.0])],
        },
    ]
}

const DRIFT: &str = "layout.difference.summed-column-drift";

/// The rows above the view the drift is read at.
const DRIFT_ROWS: usize = 128;

/// A column of `rows` rows, each three one-line 16-point texts, and a view.
fn long_column(rows: usize) -> String {
    let row = "      column\n        text \"x\"\n        text \"x\"\n        text \"x\"\n";
    app(&format!(
        "    column width=320\n{}      view height=4\n",
        row.repeat(rows)
    ))
}

/// How far, in layout units, each engine puts what stands under each number of rows, to
/// `rows`, from the sum of the heights it gives those rows' texts: the core, then the
/// current engine. Each row of the one column is read, and its view under them all. What
/// the current engine puts under rows must stand where a running sum of their heights in
/// binary32 arrives.
fn drift(rows: usize) -> Vec<[f64; 2]> {
    let plan = contract::compile(&long_column(rows)).unwrap();
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    let frames = [&core.scene, &interim.scene].map(frames_by_path);
    let frame = |engine: usize, path: &[usize]| frames[engine][path].map(f32::from_bits);
    let (mut texts, mut running) = ([0f64; 2], 0f32);
    (0..=rows)
        .map(|row| {
            let off = [0, 1].map(|engine| {
                let y = frame(engine, &[0, row])[1];
                if engine == 1 {
                    assert_eq!(y, running, "{row} rows: the current engine's running sum");
                }
                (f64::from(y) - texts[engine]) * 64.
            });
            for (engine, sum) in texts.iter_mut().enumerate().filter(|_| row < rows) {
                let text = |text| f64::from(frame(engine, &[0, row, text])[3]);
                *sum += (0..3).map(text).sum::<f64>();
            }
            if row < rows {
                running += frame(1, &[0, row])[3];
            }
            off
        })
        .collect()
}

/// The current engine's residual, in layout units, under each of these numbers of rows.
const RESIDUALS: [(usize, f64); 6] = [
    (64, 0.125),
    (128, 0.5),
    (160, 0.1640625),
    (256, -2.25),
    (512, -8.625),
    (1024, 35.5),
];

/// The witness of `layout.difference.summed-column-drift`: the difference is the current
/// engine's. The core puts what stands under rows at the sum of the heights it gives
/// their texts, exactly. The current engine puts it where a running sum of its rows'
/// heights in binary32 arrives, which is past the sum of the heights it gives its own
/// texts by a residual that grows, falls and changes sign with the depth. The comparison's
/// summed class refuses half a unit of it or more. Seed: at the depths between the stated
/// ranges the residual is less, which that class takes.
#[test]
fn the_recorded_column_drift_is_the_current_engines_running_sum() {
    let off = drift(1024);
    assert!(
        off.iter().all(|[core, _]| *core == 0.),
        "the core's texts' sum"
    );
    let residual: Vec<f64> = off.iter().map(|[_, current]| *current).collect();
    let past: Vec<usize> = (1..=1024)
        .filter(|rows| residual[*rows].abs() >= 0.5)
        .collect();
    let mut runs: Vec<[usize; 2]> = Vec::new();
    for rows in past {
        match runs.last_mut() {
            Some(run) if run[1] + 1 == rows => run[1] = rows,
            _ => runs.push([rows, rows]),
        }
    }
    assert_eq!(
        runs,
        [[128, 146], [187, 663], [674, 1024]],
        "the depths at which the residual is half a unit or more"
    );
    for (rows, units) in RESIDUALS {
        assert_eq!(residual[rows], units, "{DRIFT} under {rows} rows");
    }
}

#[test]
fn each_recorded_difference_from_the_current_engine_pins_the_cores_frame() {
    let failures = check(differences());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Seed: a pinned frame one grid unit off the core's present one is refused by its key.
#[test]
fn a_pinned_frame_the_core_does_not_publish_is_refused() {
    let mut seeded = differences();
    seeded[0].pins[0].1[3] += 1. / 64.;
    let failures = check(seeded);
    assert!(
        failures.len() == 1 && failures[0].starts_with("layout.difference.text-own-width [0, 0]"),
        "{failures:#?}"
    );
}

/// Every difference the core's frames or the awaited record do not hold as pinned.
fn check(differences: Vec<Difference>) -> Vec<String> {
    let awaited = include_str!("../../../core-plan/tests/awaited.tsv");
    let mut failures = vec![];
    for d in differences {
        if !awaited.lines().any(|l| l.split('\t').next() == Some(d.key)) {
            failures.push(format!("{}: not in the awaited record", d.key));
        }
        let plan = contract::compile(&d.source).unwrap_or_else(|e| panic!("{}: {e:?}", d.key));
        match exact_core_link::admit(&plan) {
            Ok(a) if a.missing.is_empty() => {}
            Ok(a) => {
                failures.push(format!("{}: refused {:?}", d.key, a.missing.keys()));
                continue;
            }
            Err(e) => {
                failures.push(format!("{}: refused {e}", d.key));
                continue;
            }
        }
        let mut run = Run::default();
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        open(&mut run, &mut core, &mut interim);
        let (ours, theirs) = (frames_by_path(&core.scene), frames_by_path(&interim.scene));
        let float = |f: Option<&[u32; 4]>| f.map(|f| f.map(f32::from_bits));
        for (path, pinned) in &d.pins {
            let (core_frame, current) = (float(ours.get(path)), float(theirs.get(path)));
            println!(
                "{} {path:?}: core {core_frame:?}, current {current:?}",
                d.key
            );
            if core_frame != Some(*pinned) {
                failures.push(format!(
                    "{} {path:?}: the core's frame {core_frame:?}, pinned {pinned:?}",
                    d.key
                ));
            }
        }
    }
    failures
}

/// A reply the engines take differently, recorded by its key: one row, then 4,096 whose
/// keys each join a literal to the row's short title. The core charges each occurrence its
/// key's bytes and 24 more, and its paths, which carry the key, to one budget for the
/// region, and refuses the reply as a region trap once the sum passes 64 MiB: with a 16 KiB
/// literal the keys alone pass it, with 7 KiB the keys and paths do, and with 4 KiB the
/// reply fits. The current engine bounds each key alone. The core's verdicts are pinned and
/// the current engine's printed beside them.
#[test]
fn the_recorded_reply_difference_pins_the_cores_verdicts() {
    const KEY: &str = "regions.difference.key-budget";
    let awaited = include_str!("../../../core-plan/tests/awaited.tsv");
    assert!(
        awaited.lines().any(|l| l.split('\t').next() == Some(KEY)),
        "{KEY}: not in the awaited record"
    );
    for (kib, refused) in [(16, true), (7, true), (4, false)] {
        let literal = "k".repeat(kib * 1024);
        let source = format!(
            "shape Row\n  id: number\n  title: string\nsource rows() as shape Row[]\n  url \"https://parity.example/rows\"\ncomponent App\n  resource list = rows() as shape Row[] else empty()\n  action reload\n    refresh list\n  view\n    column\n      for item in list key=`{literal}${{item.title}}`\n        text item.title\n      button press=reload testId=\"reload\"\n        text \"Reload\"\n"
        );
        let plan = contract::compile(&source).unwrap();
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        assert!(missing.is_empty(), "{KEY}: refused {missing:?}");
        let body = |n: usize| {
            let rows: Vec<_> = (0..n)
                .map(|i| format!(r#"{{"id":{i},"title":"t{i}"}}"#))
                .collect();
            format!("[{}]", rows.join(",")).into_bytes()
        };
        let bodies = [body(1), body(4_096)];
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let ours = deliveries(&mut core, &bodies);
        let last = core.engine.turns(0).last().expect("a turn").index;
        let why = core.engine.refusal(last);
        let current = deliveries(&mut interim, &bodies);
        println!("{KEY} {kib} KiB: core {ours:?} {why:?}, current {current:?}");
        let pinned = match refused {
            true => (Verdict::CommitRefused, Some("region.trap")),
            false => (Verdict::Accepted, None),
        };
        assert_eq!(
            (ours[0], (ours[1], why)),
            (Verdict::Accepted, pinned),
            "{KEY} {kib} KiB"
        );
    }
}

/// Each body delivered as the answer to the plan's one request, the first at open and each
/// later one after a press of `reload`, with every revision taken and acknowledged.
fn deliveries(host: &mut Host<impl Engine + Deadlines>, bodies: &[Vec<u8>]) -> Vec<Verdict> {
    host.engine.open("/").unwrap();
    while host.receive().unwrap().is_some() {}
    let mut verdicts = vec![];
    for (i, body) in bodies.iter().enumerate() {
        if i > 0 {
            let find = Question::Find {
                test_id: "reload".into(),
            };
            let Ok(Answered::Node(Some(node))) = host.engine.sync(find) else {
                panic!("no reload button");
            };
            host.send(Event::Press { node });
        }
        let work = host.engine.take_work();
        let [work] = &work[..] else {
            panic!("one request, not {}", work.len())
        };
        let reply = Reply::Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.clone(),
        };
        verdicts.push(host.engine.deliver(&work.capability, reply));
        while host.receive().unwrap().is_some() {}
    }
    verdicts
}
