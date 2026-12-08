//! Applied frames, finds, turns and effects across list window exchanges.
use super::*;

const PORT: usize = 96;
const ROW: usize = 24;

#[derive(Clone, Copy, Debug)]
enum Input {
    Scroll(ScrollMotion),
    Report(f64),
    Edit(&'static str),
    Resize,
    /// The host's body font changes at the viewport it has.
    Body(f32),
    /// One sample changes the body font and the viewport's height at its width.
    Sample(f32, f32),
    /// A scroll is posted and waits; the body changes twice before the host takes a
    /// revision. The first resize runs the scroll at the body it was posted at.
    Queued(ScrollMotion, f32, f32),
}

fn step<E: Engine + Deadlines>(host: &mut Host<E>, input: Input) -> Verdict {
    match input {
        Input::Scroll(motion) => {
            let node = generated::find(host, "list").expect("mounted list");
            host.send(Event::Scroll {
                node,
                motion,
                position: None,
            })
            .1
        }
        Input::Report(offset) => {
            let node = generated::find(host, "list").unwrap();
            let item = host.scene.item(node).unwrap();
            let value = offset.to_string().into_bytes();
            let mut record = Observation::new(
                7,
                host.scene.header.revision,
                host.scene.header.generation,
                node,
                item.node.generation,
                0,
                Observed::Scroll as u32,
                Phase::Completed as u32,
            );
            record.value_count = value.len() as u32;
            host.send(Event::Observed { record, value }).1
        }
        Input::Edit(name) => {
            let node = generated::find(host, name).expect("mounted editor");
            host.send(Event::Press { node }).1
        }
        Input::Resize => host.engine.resize(Viewport {
            width: 240.,
            height: 480.,
            ..VIEWPORT
        }),
        Input::Body(font) => host.engine.resize(Viewport { font, ..VIEWPORT }),
        Input::Sample(font, height) => host.engine.resize(Viewport {
            font,
            height,
            ..VIEWPORT
        }),
        Input::Queued(motion, first, second) => {
            let node = generated::find(host, "list").expect("mounted list");
            let posted = host.engine.post(Event::Scroll {
                node,
                motion,
                position: None,
            });
            assert_eq!(posted, Verdict::Queued, "{input:?}");
            let resized = host.engine.resize(Viewport {
                font: first,
                ..VIEWPORT
            });
            assert_eq!(resized, Verdict::Accepted, "{input:?}");
            host.engine.resize(Viewport {
                font: second,
                ..VIEWPORT
            })
        }
    }
}

/// The paging fixture also publishes an intrinsic status line outside its list.
#[derive(Clone, Copy)]
struct GridLines;
impl Platform for GridLines {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let m = GridBaseline.measure(text, size, width);
        Metrics::new(m.width, (m.height * 64.).round() / 64., m.baseline)
    }
}

fn list_hosts(p: &Plan) -> Result<(Host<CoreEngine>, Host<Interim>), String> {
    let core = CoreEngine::new(p, 7, grid_baseline_inputs())?;
    Ok((
        Host::new(core, p),
        reference_measured(p, VIEWPORT, Box::new(GridBaseline))?,
    ))
}

fn text_baseline(detail: &str) -> Option<&str> {
    let (_, field) = detail.strip_prefix("node ")?.split_once(' ')?;
    field.strip_prefix("text baseline: ")
}

/// Read the stock host's one fractional baseline on a document with no list.
fn stock_baseline() -> Result<Option<String>, String> {
    let p = contract::compile("component App\n  view\n    text \"status\" height=24\n")
        .map_err(|e| e.to_string())?;
    let (mut core, mut reference) = hosts(&p, false)?;
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    match (run.class(), run.every.as_slice()) {
        (0, []) => Ok(None),
        (1, [(_, "geometry", detail)]) if text_baseline(detail).is_some() => {
            Ok(text_baseline(detail).map(str::to_owned))
        }
        _ => Err(format!("list-free baseline control {:?}", run.every)),
    }
}

fn compare(source: &str, inputs: &[Input]) -> Result<(), String> {
    let p = contract::compile(source).map_err(|e| format!("compile {e}"))?;
    for (baseline, (mut core, mut reference)) in [
        (None, list_hosts(&p)?),
        (stock_baseline()?, hosts(&p, false)?),
    ] {
        let agrees = |run: &Run| {
            run.class() == 0
                || run.class() == 1
                    && baseline.as_deref().is_some_and(|expected| {
                        run.every.iter().all(|(_, kind, detail)| {
                            *kind == "geometry" && text_baseline(detail) == Some(expected)
                        })
                    })
        };
        let mut run = Run::default();
        open(&mut run, &mut core, &mut reference);
        if run.refused || !agrees(&run) {
            return Err(format!("open {:?} {:?}", run.boot, run.every));
        }
        for &input in inputs {
            let name = format!("{input:?}");
            let a = step(&mut core, input);
            let b = step(&mut reference, input);
            run.compare(&name, "verdict", a, b);
            run.checkpoint(&name, &mut core, &mut reference);
            if !agrees(&run) {
                return Err(format!("{name} {:?}", run.every));
            }
        }
    }
    Ok(())
}

#[test]
fn a_window_in_an_arm_scrolls_and_is_remade_beside_a_sibling_region() {
    for count in [0, 32] {
        let source = format!(
            r#"component App
  state shown = true
  action toggle
    shown = not shown
  view
    column
      button height=24 aria-label="Toggle" testId="toggle" press=toggle
      if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
          for i in range({count}) key=i
            view height=24 testId=`item-${{i}}`
      if not shown
        view height=24 testId="empty"
"#
        );
        compare(
            &source,
            &[
                Input::Scroll(ScrollMotion::End),
                Input::Edit("toggle"),
                Input::Edit("toggle"),
                Input::Scroll(ScrollMotion::End),
                Input::Scroll(ScrollMotion::Start),
            ],
        )
        .unwrap();
    }
}

#[test]
fn a_window_row_changes_conditional_height_in_place() {
    let source = r#"component App
  state tall = false
  action toggle
    tall = not tall
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(32) key=i
          column testId=`item-${i}`
            if tall and i == 2
              match first([48])
                case some(height)
                  view height=48 testId=`tall-${height}`
                case none
                  view height=8
            else
              view height=24
      button height=24 aria-label="Toggle" testId="toggle" press=toggle
"#;
    compare(
        source,
        &[
            Input::Scroll(ScrollMotion::Start),
            Input::Edit("toggle"),
            Input::Scroll(ScrollMotion::Start),
            Input::Edit("toggle"),
            Input::Scroll(ScrollMotion::End),
        ],
    )
    .unwrap();
}

#[test]
fn eager_list_and_keyed_rows_publish_and_scroll() {
    let inputs = [
        Input::Scroll(ScrollMotion::End),
        Input::Scroll(ScrollMotion::Start),
        Input::Resize,
    ];
    for rows in [
        "      text \"A\" height=48\n      text \"B\" height=96",
        "      for i in [1, 2, 3, 4] key=i\n        view height=48 testId=`item-${i}`",
    ] {
        compare(
            &format!("component App\n  view\n    list listStyle=\"none\" height=96 width=120 testId=\"list\"\n{rows}\n"),
            &inputs,
        )
        .unwrap();
    }
}

fn document(n: usize, margin: &str, unequal: bool, seed: usize) -> String {
    let mut actions = String::new();
    let mut buttons = String::new();
    for (place, index) in [
        ("Before", 0),
        ("Inside", n / 2),
        ("After", n.saturating_sub(1)),
    ] {
        let left = format!("rows.slice(0, {index})");
        let right = format!("rows.slice({index}, rows.length)");
        let tail = format!("rows.slice({}, rows.length)", index + 1);
        for (verb, body) in [
            (
                "insert",
                format!("{left}.concat([{}]).concat({right})", n + index + 1),
            ),
            ("remove", format!("{left}.concat({tail})")),
            (
                "move",
                format!(
                    "{left}.concat({tail}).concat(rows.slice({index}, {}))",
                    index + 1
                ),
            ),
        ] {
            let name = format!("{verb}{place}");
            actions += &format!("  action {name}\n    rows = {body}\n");
            buttons += &format!(
                "      button aria-label=\"edit\" height=24 testId=\"{name}\" press={name}\n"
            );
        }
    }
    let h = if unequal {
        format!("(i == {} ? {} : {ROW})", n / 2, [48, 12][seed % 2])
    } else {
        ROW.to_string()
    };
    format!(
        "component App\n  state rows = range({n})\n  state edges = 0\n  state divisor = 1\n  action reached\n    edges = edges + 1 / divisor\n  action fail\n    divisor = 0\n  action repair\n    divisor = 1\n  action append\n    rows = rows.concat([{}])\n{actions}  view\n    column\n      list listStyle=\"none\" virtualized=true estimated-item-height={ROW} height={PORT} width=120 reach-margin=\"{margin}\" reachend=reached testId=\"list\"\n        for i in rows key=i\n          view height={h} testId=`row-${{i}}`\n      text `${{edges}}` height=24 testId=\"edges\"\n{buttons}      button aria-label=\"edit\" height=24 testId=\"fail\" press=fail\n      button aria-label=\"edit\" height=24 testId=\"repair\" press=repair\n      button aria-label=\"edit\" height=24 testId=\"append\" press=append\n",
        n + 4
    )
}

#[test]
fn drawn_windows_edits_measurements_and_edge_retries() {
    use Input::{Edit, Resize, Scroll};
    use ScrollMotion::{By, End, Offset, Start};
    let mut failures = Vec::new();
    for (length, n) in [0, 1, PORT / ROW, 10_000].into_iter().enumerate() {
        for seed in 0..4 {
            let margin = ["0px", "0px 300%"][seed % 2];
            let src = document(n, margin, seed >= 2, seed);
            let mut edits = [
                "insertBefore",
                "insertInside",
                "insertAfter",
                "removeBefore",
                "removeInside",
                "removeAfter",
                "moveBefore",
                "moveInside",
                "moveAfter",
            ];
            edits.rotate_left(seed + length);
            if seed % 2 == 0 {
                edits.reverse();
            }
            let mut inputs = vec![
                Scroll(Offset((n / 2 * ROW) as f64)),
                Scroll(By(ROW as f64)),
                Scroll(By(PORT as f64)),
                Scroll(Offset(((n * ROW + 1) * (seed + 1) / 5) as f64)),
                Scroll(Offset((n / 2 * ROW) as f64)),
            ];
            inputs.extend(edits.map(Edit));
            inputs.extend([
                Resize,
                Scroll(Start),
                Edit("fail"),
                Scroll(End),
                Edit("repair"),
                Scroll(End),
                Scroll(End),
                Edit("append"),
                Scroll(End),
                Scroll(Start),
                Scroll(End),
            ]);
            if let Err(detail) = compare(&src, &inputs) {
                failures.push(format!("n={n} seed={seed} ordered: {detail}"));
            }
            let mut rng = contract_difftest::rng::Rng::new((length * 4 + seed) as u64);
            for end in (1..inputs.len()).rev() {
                let other = rng.below((end + 1) as u64) as usize;
                inputs.swap(end, other);
            }
            if let Err(detail) = compare(&src, &inputs) {
                failures.push(format!("n={n} seed={seed} shuffled: {detail}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn one_scroll_journals_the_final_value_of_each_slot_written_by_its_edge() {
    use Input::{Edit, Scroll};
    let source = document(4, "0px", true, 2)
        .replace(
            "  state edges = 0",
            "  state edges = 0\n  state odd = false",
        )
        .replace(
            "    edges = edges + 1 / divisor",
            "    edges = edges + 1 / divisor\n    odd = not odd",
        );
    let inputs = [
        Edit("insertAfter"),
        Edit("removeBefore"),
        Edit("removeInside"),
        Edit("insertBefore"),
        Scroll(ScrollMotion::End),
    ];
    compare(&source, &inputs).unwrap();
    let p = contract::compile(&source).unwrap();
    let mut reference = reference_host(&p).unwrap();
    reference.engine.open("/").unwrap();
    reference.receive().unwrap();
    for input in inputs {
        assert_eq!(step(&mut reference, input), Verdict::Accepted);
    }
    let last = reference.engine.turns(0).pop().unwrap();
    assert_eq!(last.writes.len(), 1);
    assert_eq!(
        (last.writes[0].slot.as_str(), last.writes[0].value.as_str()),
        ("edges", "2")
    );
}

#[test]
fn a_typed_list_maximum_refuses_the_edit_and_accepts_the_next_one() {
    let source = r#"component App
  state values: number[2] = [1]
  action append
    values = values.concat([2])
  action repair
    values = []
  view
    column
      text `${values.length}` height=24 testId="count"
      button "Append" press=append testId="append"
      button "Repair" press=repair testId="repair"
"#;
    let p = contract::compile(source).unwrap();
    let (mut core, mut reference) = list_hosts(&p).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    for (edit, verdict, count) in [
        ("append", Verdict::Accepted, 2),
        ("append", Verdict::CommitRefused, 2),
        ("repair", Verdict::Accepted, 0),
        ("append", Verdict::Accepted, 1),
    ] {
        assert_eq!(step(&mut reference, Input::Edit(edit)), verdict);
        assert_eq!(step(&mut core, Input::Edit(edit)), verdict);
        run.checkpoint(edit, &mut core, &mut reference);
        assert_eq!(run.class(), 0, "{:?}", run.every);
        let id = generated::find(&mut core, "count").unwrap();
        assert_eq!(
            core.engine.sync(Question::Text { node: id }),
            Ok(Answered::Texts(vec![count.to_string()]))
        );
    }
}

#[test]
fn the_margin_rearms_on_a_measured_exit_an_append_and_a_refused_handler() {
    use Input::{Edit, Scroll};
    use ScrollMotion::{By, End, Offset, Start};
    for (margin, near) in [
        ("0px", 32. * 24. - 96. - 1.),
        ("0px 300%", 32. * 24. - 4. * 96. - 1.),
    ] {
        let p = contract::compile(&document(32, margin, false, 0)).unwrap();
        let (mut core, mut reference) = list_hosts(&p).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut reference);
        for (input, verdict, edges) in [
            (Scroll(Offset(near - 24.)), Verdict::Accepted, 0),
            (Scroll(By(26.)), Verdict::Accepted, 1),
            (Scroll(End), Verdict::Accepted, 1),
            (Scroll(End), Verdict::Accepted, 1),
            (Edit("append"), Verdict::Accepted, 1),
            (Scroll(End), Verdict::Accepted, 2),
            (Scroll(Start), Verdict::Accepted, 2),
            (Edit("fail"), Verdict::Accepted, 2),
            (Scroll(End), Verdict::CommitRefused, 2),
            (Edit("repair"), Verdict::Accepted, 2),
            (Scroll(End), Verdict::Accepted, 3),
            (Scroll(End), Verdict::Accepted, 3),
        ] {
            let b = step(&mut reference, input);
            assert_eq!(b, verdict, "{margin} {input:?}");
            assert_eq!(step(&mut core, input), b);
            run.checkpoint("edge", &mut core, &mut reference);
            assert_eq!(run.class(), 0, "{:?}", run.every);
            let id = generated::find(&mut core, "edges").unwrap();
            assert_eq!(
                core.engine.sync(Question::Text { node: id }),
                Ok(Answered::Texts(vec![edges.to_string()])),
                "{margin} {input:?}"
            );
        }
    }
}

#[test]
fn changing_the_viewport_changes_the_measured_window() {
    let source = r#"component App
  view
    column height="100%"
      list listStyle="none" virtualized=true estimated-item-height=24 height="50%" width="100%" testId="list"
        for i in range(100) key=i
          view height=(i == 30 ? 48 : 24)
"#;
    let p = contract::compile(source).unwrap();
    let (mut core, mut reference) = list_hosts(&p).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    let list = generated::find(&mut core, "list").unwrap();
    for (input, height) in [
        (Input::Scroll(ScrollMotion::Offset(700.)), 320.),
        (Input::Resize, 240.),
        (Input::Scroll(ScrollMotion::By(0.)), 240.),
        (Input::Scroll(ScrollMotion::End), 240.),
    ] {
        assert_eq!(step(&mut reference, input), Verdict::Accepted);
        assert_eq!(step(&mut core, input), Verdict::Accepted);
        run.checkpoint("resize", &mut core, &mut reference);
        assert_eq!(run.class(), 0, "{:?}", run.every);
        assert_eq!(core.scene.item(list).unwrap().node.height, height);
    }
}

/// A committed body change makes every measured row height stale, as a width change
/// does: a row whose named style sets a `1em` height is 27 points tall at the 16-point
/// body and 31 at 20. Two windows are measured at 16; the body changes at the same width
/// and the window in view is measured again; the first window is revisited. Its rows
/// mount at 31 points, and the list counts none of their old heights as measured, so the
/// scroll measures them before it settles, on the extent the current engine settles on.
/// A list that kept the old heights as measured settles that scroll at 2,374 points,
/// one row more mounted.
#[test]
fn a_body_change_invalidates_the_measured_rows_of_a_list() {
    let source = r#"component App
  view
    column height="100%"
      list listStyle="none" virtualized=true estimated-item-height=24 height="50%" width="100%" testId="list"
        for i in range(100) key=i
          view font-size="-exact-title1" height="1em"
"#;
    let settled = settled_in(
        source,
        &[
            Input::Scroll(ScrollMotion::Offset(540.)),
            Input::Scroll(ScrollMotion::Offset(0.)),
            Input::Scroll(ScrollMotion::Offset(540.)),
            Input::Body(20.),
            Input::Scroll(ScrollMotion::By(0.)),
            Input::Scroll(ScrollMotion::Offset(0.)),
            Input::Scroll(ScrollMotion::End),
        ],
    );
    settled.iter().for_each(|step| step.agrees("the revisit"));
    // The revisit: 41 rows are measured at 31 points and 13 stand at the 27 points they
    // had, as estimates, beside 46 at the 24-point estimate; the port is 320 points.
    assert_eq!(settled[5].scrolled[0], Some((0., 2406.)));
    assert_eq!(41. * 31. + 13. * 27. + 46. * 24. - 320., 2406.);
}

/// The rows of the body-change schedules: a named style sets each row's `1em` height, 27
/// points at the 16-point body and 31 at 20.
const NAMED_ROWS: &str = r#"component App
  state rows = range(100)
  action fewer
    rows = rows.slice(0, 60)
  view
    column height="100%"
      list listStyle="none" virtualized=true estimated-item-height=24 height="50%" width="100%" testId="list"
        for i in rows key=i
          view font-size="-exact-title1" height="1em"
      button aria-label="edit" height=24 testId="fewer" press=fewer
"#;

/// One step of a schedule on both engines, the core first.
struct Settled {
    /// The step's place in its schedule, and its input.
    step: (usize, String),
    /// Whether the step is a scroll each engine accepted.
    scroll: bool,
    /// The position the step's scroll settled at, as each turn journal holds it.
    scrolled: [Option<(f64, f64)>; 2],
    /// The offset and the maximum each engine retains for the list after the step.
    retained: [Option<(f64, f64)>; 2],
    class: usize,
    every: String,
}

impl Settled {
    /// The engines agree after the step: each retains a position for the list, and an
    /// accepted scroll settled at one on each; the two retained positions are one, the
    /// two settled positions are one, and the scenes are equal.
    fn agrees(&self, schedule: &str) {
        let (at, input) = &self.step;
        let (scrolled, retained, every) = (self.scrolled, self.retained, &self.every);
        let step = format!("{schedule}, step {at}");
        assert!(
            retained[0].is_some(),
            "{step}: no position retained after {input}"
        );
        if self.scroll {
            assert!(scrolled[0].is_some(), "{step}: no position of {input}");
        }
        assert_eq!(
            (retained[0], scrolled[0], self.class),
            (retained[1], scrolled[1], 0),
            "{step}: {every}"
        );
    }
}

/// The offset and the maximum each engine retains for the list, read with no input, by
/// the probes a development build of each engine carries.
#[cfg(debug_assertions)]
fn retained(
    core: &mut Host<CoreEngine>,
    reference: &mut Host<Interim>,
    _: [Option<(f64, f64)>; 2],
) -> [Option<(f64, f64)>; 2] {
    let node = generated::find(core, "list").expect("mounted list");
    let ours = core.engine.probe_window_position(node);
    let node = generated::find(reference, "list").expect("mounted list");
    let theirs = reference.engine.probe_scroll_position(node).ok();
    [ours, theirs].map(|p| p.map(|p| (p.offset, p.maximum)))
}

/// A release build carries no probe: the position is the last a scroll settled at.
#[cfg(not(debug_assertions))]
fn retained(
    _: &mut Host<CoreEngine>,
    _: &mut Host<Interim>,
    last: [Option<(f64, f64)>; 2],
) -> [Option<(f64, f64)>; 2] {
    last
}

/// Run a schedule on both engines and give, for each step, the position its scroll
/// settled at, the position each engine retains after it and the class of the scenes'
/// comparison.
fn settled_in(source: &str, inputs: &[Input]) -> Vec<Settled> {
    let p = contract::compile(source).unwrap();
    let (mut core, mut reference) = list_hosts(&p).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    let mut settled = vec![];
    let mut last = [Some((0., 0.)); 2];
    for &input in inputs {
        let verdicts = (step(&mut core, input), step(&mut reference, input));
        let accepted = (Verdict::Accepted, Verdict::Accepted);
        assert_eq!(verdicts, accepted, "{input:?}");
        let scrolled = [position(&core), position(&reference)];
        run.checkpoint(&format!("{input:?}"), &mut core, &mut reference);
        last = [0, 1].map(|engine| scrolled[engine].or(last[engine]));
        let retained = retained(&mut core, &mut reference, last);
        println!("{input:?}: settled {scrolled:?}, retained {retained:?}");
        settled.push(Settled {
            step: (settled.len(), format!("{input:?}")),
            scroll: matches!(input, Input::Scroll(_) | Input::Queued(..)),
            scrolled,
            retained,
            class: run.class(),
            every: format!("{:?}", run.every),
        });
    }
    settled
}

fn settled(inputs: &[Input]) -> Vec<Settled> {
    settled_in(NAMED_ROWS, inputs)
}

/// A body change at an unchanged width, then a scroll straight to a window that shares no
/// row with the one mounted: the mounted rows are laid out at the new body already, and
/// their heights are measured before they leave, as the current engine reads them. A
/// list that skips them keeps their old heights as estimates and settles on another
/// extent. No scroll of zero stands between the change and the jump.
#[test]
fn a_jump_after_a_body_change_measures_the_rows_it_evicts() {
    use Input::{Body, Scroll};
    use ScrollMotion::{End, Offset};
    for jump in [Offset(1500.), End, Offset(0.)] {
        let inputs = [
            Scroll(Offset(540.)),
            Body(20.),
            Scroll(jump),
            Scroll(Offset(0.)),
        ];
        let jump = format!("{jump:?}");
        settled(&inputs).iter().for_each(|step| step.agrees(&jump));
    }
}

/// A body change and a write to the list with no report between them: the press takes
/// forty rows from the list while the heights the list holds are of the old body, and
/// the scrolls after it settle where the current engine's do.
#[test]
fn a_body_change_and_a_write_to_the_list_settle_as_the_current_engine() {
    use Input::{Body, Edit, Scroll};
    use ScrollMotion::{By, End, Offset};
    for after in [vec![Scroll(End)], vec![Scroll(By(0.)), Scroll(End)], vec![]] {
        let mut inputs = vec![Scroll(Offset(540.)), Body(20.), Edit("fewer")];
        inputs.extend(after);
        inputs.extend([Scroll(Offset(0.)), Scroll(End)]);
        let schedule = format!("{inputs:?}");
        settled(&inputs)
            .iter()
            .for_each(|step| step.agrees(&schedule));
    }
}

/// One resize changes the body and writes the list, in the one turn the sample is: the
/// list's rows are counted from the window's height, so the sample that changes the body
/// at the same width takes forty of them. The list then holds 60 rows on both engines,
/// read before any other input where a development build carries the probes, and every
/// scroll after it settles where the current engine's does.
#[test]
fn a_resize_that_changes_the_body_and_writes_the_list_is_one_turn() {
    use Input::{Sample, Scroll};
    use ScrollMotion::{By, End, Offset};
    let source = r#"shape Window
  height: number

component App
  resource window = exactViewport() as shape Window
  derive rows = range(window.height == 640 ? 100 : 60)
  view
    column height="100%"
      list listStyle="none" virtualized=true estimated-item-height=24 height=320 width="100%" testId="list"
        for i in rows key=i
          view font-size="-exact-title1" height="1em"
"#;
    for after in [vec![Scroll(End)], vec![Scroll(By(0.)), Scroll(End)], vec![]] {
        let mut inputs = vec![Scroll(Offset(540.)), Sample(20., 600.)];
        inputs.extend(after);
        inputs.extend([Scroll(Offset(0.)), Scroll(End), Sample(16., 640.)]);
        inputs.extend([Scroll(End), Scroll(Offset(0.))]);
        let settled = settled_in(source, &inputs);
        let schedule = format!("{inputs:?}");
        settled.iter().for_each(|step| step.agrees(&schedule));
        // A hundred rows at the 24-point estimate are 2,080 points past the port. The
        // first scroll to the end after the sample reaches fewer, and where a
        // development build carries the probes the sample alone left fewer: the write
        // is the resize's own.
        let hundred = 100. * 24. - 320.;
        let mut after = settled[2..].iter().zip(&inputs[2..]);
        let end = after.find(|(_, input)| matches!(input, Scroll(End)));
        let reached = end
            .and_then(|(step, _)| step.scrolled[0])
            .expect("an end")
            .1;
        assert!(reached < hundred, "{reached}");
        if cfg!(debug_assertions) {
            let written = settled[1].retained[0].expect("a position").1;
            assert!(written < hundred, "{written}");
        }
    }
}

/// A scroll is posted and waits while the body changes twice before the host takes a
/// revision: the first resize runs the scroll at the body it was posted at, and the list
/// meets both bodies before one publication. Each engine journals the scroll's position,
/// retains one position after the two resizes, and settles the scrolls after them alike.
/// The rows are a whole number of points tall at each body, so no row's height is
/// rounded to the grid.
#[test]
fn a_queued_scroll_and_two_body_changes_before_the_commit_settle_as_the_current_engine() {
    use exact_kernel::style::relative::{text_style, text_style_size};
    use Input::{Queued, Scroll};
    use ScrollMotion::{End, Offset};
    let title = text_style("-exact-title1").unwrap();
    for body in [16., 20., 28.] {
        assert_eq!(text_style_size(title, body).fract(), 0., "{body}");
    }
    for queued in [Offset(1500.), End, Offset(0.)] {
        let inputs = [
            Scroll(Offset(540.)),
            Queued(queued, 20., 28.),
            Scroll(Offset(0.)),
            Scroll(End),
        ];
        let queued = format!("{queued:?}");
        settled(&inputs)
            .iter()
            .for_each(|step| step.agrees(&queued));
    }
}

/// The position the engine's last scroll settled at, as its turn journal holds it.
fn position<E: Engine + Deadlines>(host: &Host<E>) -> Option<(f64, f64)> {
    let turns = host.engine.turns(host.turns);
    turns.iter().rev().find_map(|t| match &t.cause {
        Cause::Event(Event::Scroll {
            position: Some(p), ..
        }) => Some((p.offset, p.maximum)),
        _ => None,
    })
}

#[test]
fn relative_scroll_uses_the_last_host_position_after_a_keyed_correction() {
    use Input::{Edit, Scroll};
    use ScrollMotion::{By, Offset};
    compare(
        &document(32, "0px", true, 3),
        &[
            Scroll(Offset(385.)),
            Edit("insertBefore"),
            Scroll(By(0.)),
            Edit("removeInside"),
            Scroll(By(24.)),
            Edit("moveBefore"),
            Scroll(By(-12.)),
        ],
    )
    .unwrap();
}

#[test]
fn a_row_can_press_after_leaving_and_returning_to_the_window() {
    let source = r#"component App
  state chosen = -1
  action pick(value: number)
    chosen = value
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(100) key=i
          button height=24 testId=`pick-${i}` press=pick(i) aria-label="Select"
      text `${chosen}` height=24 testId="chosen"
"#;
    compare(
        source,
        &[
            Input::Scroll(ScrollMotion::Offset(1200.)),
            Input::Edit("pick-50"),
            Input::Scroll(ScrollMotion::Start),
            Input::Edit("pick-0"),
            Input::Scroll(ScrollMotion::Offset(1200.)),
            Input::Edit("pick-50"),
        ],
    )
    .unwrap();
}

#[test]
fn a_presented_scroll_reports_its_edge_action_verdict() {
    compare(
        &document(100, "0px", false, 0),
        &[
            Input::Report(0.),
            Input::Edit("fail"),
            Input::Report(2400.),
            Input::Edit("repair"),
            Input::Report(2400.),
        ],
    )
    .unwrap();
}

#[test]
fn previously_measured_zero_height_rows_can_return_to_the_window() {
    let source = r#"component App
  state hidden = true
  action toggle
    hidden = not hidden
  view
    column
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for i in range(24) key=i
          view height=(hidden ? 0 : 24) testId=`item-${i}`
      button aria-label="Toggle" testId="toggle" height=24 press=toggle
"#;
    compare(
        source,
        &[
            Input::Scroll(ScrollMotion::Start),
            Input::Edit("toggle"),
            Input::Scroll(ScrollMotion::End),
            Input::Edit("toggle"),
            Input::Scroll(ScrollMotion::Start),
        ],
    )
    .unwrap();
}

fn take_page<E: Engine + Deadlines>(host: &mut Host<E>) -> E::Capability {
    let calls = host.engine.take_work();
    assert_eq!(calls.len(), 1);
    calls.into_iter().next().unwrap().capability
}

fn reply(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_vec(),
    }
}

#[test]
fn drawn_row_heights_survive_an_answer_a_scroll_and_replacement() {
    let source = r#"shape Row
  id: number
  tall: bool
source fetchRows() as shape Row[]
  url "https://rows.example/items"
component App
  resource rows = fetchRows() as shape Row[] else empty()
  action refreshRows
    refresh rows
  view
    column
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for row in rows key=row.id
          view height=(row.tall ? 55 : 11) testId=`item-${row.id}`
      button aria-label="Refresh" press=refreshRows height=24 testId="refresh"
"#;
    let p = contract::compile(source).unwrap();
    for n in [0, 1, 4, 10_000] {
        let (mut core, mut reference) = list_hosts(&p).unwrap();
        core.engine.open("/").unwrap();
        reference.engine.open("/").unwrap();
        let mut run = Run::default();
        for seed in [11u32, 203] {
            let a = take_page(&mut core);
            let b = take_page(&mut reference);
            run.checkpoint("request", &mut core, &mut reference);
            let mut draw = seed;
            let body = serde_json::to_vec(
                &(0..n)
                    .map(|id| {
                        draw = draw.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        serde_json::json!({"id":id,"tall":draw>>31 == 0})
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            assert_eq!(core.engine.deliver(&a, reply(&body)), Verdict::Accepted);
            assert_eq!(
                reference.engine.deliver(&b, reply(&body)),
                Verdict::Accepted
            );
            run.checkpoint("reply", &mut core, &mut reference);
            for motion in [
                ScrollMotion::Offset(f64::from(n * 8)),
                ScrollMotion::By(24.),
                ScrollMotion::End,
                ScrollMotion::Start,
            ] {
                assert_eq!(
                    step(&mut reference, Input::Scroll(motion)),
                    Verdict::Accepted
                );
                assert_eq!(step(&mut core, Input::Scroll(motion)), Verdict::Accepted);
                run.checkpoint("drawn rows", &mut core, &mut reference);
                assert_eq!(run.class(), 0, "{n} {seed} {:?}", run.every);
            }
            if seed == 11 {
                assert_eq!(
                    step(&mut reference, Input::Edit("refresh")),
                    Verdict::Accepted
                );
                assert_eq!(step(&mut core, Input::Edit("refresh")), Verdict::Accepted);
            }
        }
    }
}

#[test]
fn a_paged_reply_refreshes_once_below_the_page_limit() {
    let src = include_str!("../../../../apps/web-fixture/reach/app.contract");
    let p = contract::compile(src).unwrap();
    let admission = exact_core_link::admit(&p).unwrap();
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);
    let mut inputs = measured();
    inputs.platform = Box::new(SizeOnly(GridLines));
    let core = CoreEngine::new(&p, 7, inputs).unwrap();
    let grid = (
        Host::new(core, &p),
        reference_measured(&p, VIEWPORT, Box::new(GridLines)).unwrap(),
    );
    let control = contract::compile(
        "component App\n  view\n    column\n      view height=200 width=320\n      text \"status\"\n",
    ).unwrap();
    let (mut c, mut r) = hosts(&control, false).unwrap();
    let mut baseline = Run::default();
    open(&mut baseline, &mut c, &mut r);
    assert!(baseline.class() <= 1, "{:?}", baseline.every);
    fn field(detail: &str) -> Option<&str> {
        detail
            .strip_prefix("node ")?
            .split_once(' ')
            .map(|(_, f)| f)
    }
    let stock: std::collections::BTreeSet<_> = baseline
        .every
        .iter()
        .map(|(_, k, d)| {
            assert_eq!(*k, "geometry");
            field(d).expect("host geometry")
        })
        .collect();
    for (raw, (mut core, mut reference)) in [(false, grid), (true, hosts(&p, false).unwrap())] {
        core.engine.open("/").unwrap();
        reference.engine.open("/").unwrap();
        let mut run = Run::default();
        for n in [32, 64] {
            let a = take_page(&mut core);
            let b = take_page(&mut reference);
            run.checkpoint("request", &mut core, &mut reference);
            let rows: Vec<_> = (0..n)
                .map(|id| {
                    serde_json::json!({
                        "id": id.to_string(),
                        "title": format!("Page {id}"),
                        "final": false
                    })
                })
                .collect();
            let body = serde_json::to_vec(&rows).unwrap();
            assert_eq!(core.engine.deliver(&a, reply(&body)), Verdict::Accepted);
            assert_eq!(
                reference.engine.deliver(&b, reply(&body)),
                Verdict::Accepted
            );
            run.checkpoint("page", &mut core, &mut reference);
            fn end(host: &mut Host<impl Engine + Deadlines>) -> Verdict {
                let node = generated::find(host, "pages").unwrap();
                host.send(Event::Scroll {
                    node,
                    motion: ScrollMotion::End,
                    position: None,
                })
                .1
            }
            assert_eq!(end(&mut core), Verdict::Accepted);
            assert_eq!(end(&mut reference), Verdict::Accepted);
        }
        run.checkpoint("last page", &mut core, &mut reference);
        assert!(
            run.class() == 0
                || raw
                    && run.class() == 1
                    && run.every.iter().all(|(_, k, d)| {
                        *k == "geometry" && field(d).is_some_and(|f| stock.contains(f))
                    }),
            "{:?}",
            run.every
        );
        assert!(core.engine.take_work().is_empty() && reference.engine.take_work().is_empty());
    }
}

#[test]
fn the_platform_cell_inset_follows_the_authored_row_inside_the_wrapper() {
    compare(
        "component App\n  view\n    list height=96 width=160 testId=\"list\"\n      row height=48 padding-left=3\n        view width=16 height=32 testId=\"inside\"\n      input height=48 aria-label=\"Name\" testId=\"field\"\n",
        &[Input::Resize],
    )
    .unwrap();
    for mode in ["", " virtualized=true estimated-item-height=32"] {
        let source=format!("component App\n  view\n    list{mode} height=96 width=160 testId=\"list\"\n      for i in range(32) key=i\n        row height=32\n          view width=16 height=32 testId=`item-${{i}}`\n");
        compare(
            &source,
            &[
                Input::Scroll(ScrollMotion::End),
                Input::Scroll(ScrollMotion::Start),
            ],
        )
        .unwrap();
    }
}

#[test]
fn an_unimplemented_window_policy_names_the_authored_repair() {
    fn check(src: &str, key: &str, repair: &str) {
        let p = contract::compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        check_plan(&p, key, repair);
    }
    fn check_plan(p: &Plan, key: &str, repair: &str) {
        let admission = exact_core_link::admit(p).unwrap();
        assert!(
            admission.missing.contains_key(key),
            "{key}: {:?}",
            admission.missing
        );
        let reason = exact_core_plan::require_supported::<{ u32::MAX }>(&admission).unwrap_err();
        assert!(reason.contains(repair), "{reason}");
    }
    for (opt, key, repair) in [
        (
            "display=\"flex\" estimated-item-width=24",
            "list.window-axis",
            "vertical block",
        ),
        (
            "scroll-start=\"end\"",
            "list.window-policy",
            "default scroll origin",
        ),
        ("padding-top=8", "list.window-insets", "inside each row"),
    ] {
        check(&format!("component App\n  view\n    list listStyle=\"none\" virtualized=true height=96 width=120 {opt}\n      for i in range(100) key=i\n        view width=24 height=24\n"),key,repair);
    }
    for (parent, option, key, repair) in [
        (
            "view",
            "margin-top=12",
            "list.collapsing-margin",
            "flex parent",
        ),
        (
            "column",
            "align-content=\"end\"",
            "list.content-alignment",
            "block start",
        ),
        (
            "column",
            "flex-basis=\"25%\"",
            "list.percentage-box",
            "fixed lengths",
        ),
        (
            "row",
            "padding-left=\"25%\"",
            "list.percentage-box",
            "fixed lengths",
        ),
        (
            "column",
            "border-top-left-radius=\"25%\"",
            "list.percentage-box",
            "fixed lengths",
        ),
    ] {
        check(
            &format!("component App\n  view\n    {parent}\n      list width=120 height=40 {option}\n        view height=120\n"),
            key, repair,
        );
    }
    let nested = "        column height=48\n          list virtualized=true height=24\n            for j in range(3) key=j\n              view height=24\n";
    check(
        &format!("component App\n  view\n    list listStyle=\"none\" virtualized=true height=96 width=120\n      for i in range(10) key=i\n{nested}"),
        "list.nested-window",
        "eager list inside a windowed row",
    );
    // The compiler already rejects a static sibling inside the port. Seed one
    // in the plan to exercise the core's refusal of the same invalid shape.
    let src = "component App\n  view\n    list virtualized=true height=96\n      for i in range(32) key=i\n        view height=24\n";
    let base = contract::compile(src).unwrap();
    let view = exact_plan::PlanView::new(&base);
    let mut b = exact_plan::builder::PlanBuilder::from_plan(base.clone());
    b.node(
        base.node(exact_plan::NodesId(1)).node_type,
        Some(exact_plan::NodesId(0)),
        None,
        view.region_order(exact_plan::RegionsId(0)) + 1,
        &[],
        &[],
        None,
    );
    check_plan(
        &b.finish().unwrap(),
        "list.window-content",
        "one keyed loop",
    );
    // Two flow roots in a row: the compiler rejects them too, so the second root is
    // seeded in the plan.
    let arm = view.node_arm(exact_plan::NodesId(1));
    assert!(arm.is_some() && view.node_parent(exact_plan::NodesId(1)).is_none());
    let mut b = exact_plan::builder::PlanBuilder::from_plan(base.clone());
    b.node(
        base.node(exact_plan::NodesId(1)).node_type,
        None,
        arm,
        view.node_order(exact_plan::NodesId(1)) + 1,
        &[],
        &[],
        None,
    );
    check_plan(&b.finish().unwrap(), "list.row-root", "one flow root");
}

#[test]
fn the_generated_window_product_publishes_the_same_edge_and_mounted_rows() {
    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/list.links.rs"));
    let p = Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/list.plan"))).unwrap();
    let engine = CoreEngine::<
        { LINKS.data.is_some() },
        { exact_core_engine::edits(&LINKS) },
        { exact_core_engine::routes(&LINKS) },
        { LINKS.selection() },
    >::product(&p, 7, grid_baseline_inputs(), LINKS)
    .unwrap();
    let mut core = Host::new(engine, &p);
    let mut reference = reference_measured(&p, VIEWPORT, Box::new(GridBaseline)).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    assert_eq!(run.class(), 0, "{:?}", run.every);
    for input in [
        Input::Scroll(ScrollMotion::End),
        Input::Edit("toggle"),
        Input::Edit("toggle"),
        Input::Scroll(ScrollMotion::Start),
        Input::Scroll(ScrollMotion::End),
    ] {
        assert_eq!(step(&mut reference, input), Verdict::Accepted);
        assert_eq!(step(&mut core, input), Verdict::Accepted);
        run.checkpoint("window", &mut core, &mut reference);
        assert_eq!(run.class(), 0, "{input:?}: {:?}", run.every);
    }
}

#[test]
fn the_measured_window_exchanges_stateful_rows_and_its_scroll_binding() {
    let source = include_str!("../../../cost/fixtures/rows.contract");
    let column = "      column\n        for";
    assert_eq!(source.matches(column).count(), 1);
    let list = "      list testId=\"window\" virtualized=true height=96 estimated-item-height=32 scrollTop=offset\n        for";
    let p = contract::compile(&source.replace(column, list)).unwrap();
    struct WholePoints;
    impl Platform for WholePoints {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let m = Measurer.measure(text, size, width);
            Metrics::new(m.width.round(), m.height.round(), m.baseline.round())
        }
    }
    for whole in [true, false] {
        let (mut core, mut reference) = if whole {
            let mut host = measured();
            host.platform = Box::new(SizeOnly(WholePoints));
            let core = CoreEngine::new(&p, 7, host).unwrap();
            (
                Host::new(core, &p),
                reference_measured(&p, VIEWPORT, Box::new(WholePoints)).unwrap(),
            )
        } else {
            hosts(&p, false).unwrap()
        };
        core.engine.open("/").unwrap();
        reference.engine.open("/").unwrap();
        let a = take_page(&mut core);
        let b = take_page(&mut reference);
        let mut run = Run::default();
        run.checkpoint("startup", &mut core, &mut reference);
        let body = serde_json::to_vec(
            &(0..100)
                .map(|id| serde_json::json!({"id":id,"title":"Row"}))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(core.engine.deliver(&a, reply(&body)), Verdict::Accepted);
        assert_eq!(
            reference.engine.deliver(&b, reply(&body)),
            Verdict::Accepted
        );
        run.checkpoint("rows", &mut core, &mut reference);
        for input in [
            Input::Edit("row-0"),
            Input::Edit("scroll"),
            Input::Scroll(ScrollMotion::By(32.)),
            Input::Scroll(ScrollMotion::End),
            Input::Scroll(ScrollMotion::Start),
            Input::Edit("row-0"),
        ] {
            fn apply<E: Engine + Deadlines>(host: &mut Host<E>, input: Input) -> Verdict {
                if let Input::Scroll(motion) = input {
                    let node = generated::find(host, "window").unwrap();
                    host.send(Event::Scroll {
                        node,
                        motion,
                        position: None,
                    })
                    .1
                } else {
                    step(host, input)
                }
            }
            assert_eq!(apply(&mut reference, input), Verdict::Accepted);
            assert_eq!(apply(&mut core, input), Verdict::Accepted);
            run.checkpoint("exchange", &mut core, &mut reference);
            assert_eq!(
                run.class(),
                usize::from(!whole),
                "{whole} {input:?} {:?}",
                run.every
            );
        }
    }
}

#[test]
fn the_estimate_and_the_authored_count_choose_the_first_window() {
    for (options, count) in [
        ("", 16),
        ("estimated-item-height=128", 4),
        ("initial-item-count=1", 1),
        ("initial-item-count=64", 64),
    ] {
        let source = format!("component App\n  view\n    list virtualized=true height=96 {options} testId=\"list\"\n      for i in range(72) key=i\n        view height=32 testId=`item-${{i}}`\n");
        let p = contract::compile(&source).unwrap();
        let (mut core, mut reference) = hosts(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut reference);
        for i in [0, count - 1, count, 71] {
            let name = format!("item-{i}");
            let held = i < count;
            assert_eq!(
                generated::find(&mut reference, &name).is_some(),
                held,
                "{options} {i}"
            );
            assert_eq!(generated::find(&mut core, &name).is_some(), held);
        }
        assert_eq!(run.class(), 0, "{:?}", run.every);
        for motion in [ScrollMotion::Offset(380.), ScrollMotion::Start] {
            assert_eq!(
                step(&mut reference, Input::Scroll(motion)),
                Verdict::Accepted
            );
            assert_eq!(step(&mut core, Input::Scroll(motion)), Verdict::Accepted);
            run.checkpoint("measured", &mut core, &mut reference);
            assert_eq!(run.class(), 0, "{options} {:?}", run.every);
        }
    }
}

#[test]
fn a_row_estimate_between_layout_units_names_the_repair() {
    let source = "component App\n  view\n    list virtualized=true estimated-item-height=24.1 height=96\n      for i in range(120) key=i\n        view height=24\n";
    let p = contract::compile(source).unwrap();
    let refusal = CoreEngine::new(&p, 7, measured())
        .err()
        .expect("off-grid spacer estimate");
    assert!(
        refusal.contains("list.estimate-precision") && refusal.contains("1/64"),
        "{refusal}"
    );
}

#[test]
fn an_extent_beyond_the_layout_range_keeps_the_previous_window() {
    let source = r#"component App
  state n = 2
  action grow
    n = 100
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=1000000 height=96 width=160 testId="list"
        for i in range(n) key=i
          view height=24 testId=`item-${i}`
      button aria-label="Grow" press=grow height=24 testId="grow"
"#;
    let p = contract::compile(source).unwrap();
    let (mut core, _) = hosts(&p, false).unwrap();
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    let before = frames_by_path(&core.scene);
    let at = core.engine.turns(0).len() as u64;
    let v = step(&mut core, Input::Edit("grow"));
    assert_eq!(v, Verdict::CommitRefused);
    assert_eq!(core.engine.refusal(at), Some("list.extent-range"));
    core.receive().unwrap();
    assert_eq!(frames_by_path(&core.scene), before);
    assert!(generated::find(&mut core, "item-99").is_none());
}

#[test]
fn an_intrinsic_text_row_measures_and_scrolls_in_a_virtualized_window() {
    let source = "component App\n  view\n    list listStyle=\"none\" virtualized=true height=96 width=160 testId=\"list\"\n      for i in range(40) key=i\n        view\n          text \"row\" testId=`item-${i}`\n";
    compare(
        &source.replace("text \"row\"", "text \"row\" height=24"),
        &[
            Input::Scroll(ScrollMotion::End),
            Input::Scroll(ScrollMotion::Start),
        ],
    )
    .unwrap();
    let p = contract::compile(source).unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, measured()).unwrap(), &p);
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    assert!(generated::find(&mut core, "item-0").is_some());
    assert_eq!(
        step(&mut core, Input::Scroll(ScrollMotion::End)),
        Verdict::Accepted
    );
    assert!(generated::find(&mut core, "item-39").is_some());
    assert_eq!(
        step(&mut core, Input::Scroll(ScrollMotion::Start)),
        Verdict::Accepted
    );
    assert!(generated::find(&mut core, "item-0").is_some());
    // A virtualized list with `flex=1` (`flex-basis: 0%`) lays out identically in both engines.
    let flex_list = "component App\n  view\n    column width=160 height=120\n      list listStyle=\"none\" virtualized=true flex=1 min-height=0 width=\"100%\" testId=\"list\"\n        for i in range(40) key=i\n          view height=24 testId=`item-${i}`\n";
    compare(
        flex_list,
        &[
            Input::Scroll(ScrollMotion::End),
            Input::Scroll(ScrollMotion::Start),
        ],
    )
    .unwrap();
}

#[test]
fn a_fractional_row_does_not_accumulate_rounding_across_the_window() {
    fn source(height: &str) -> String {
        format!("component App\n  view\n    list listStyle=\"none\" virtualized=true estimated-item-height=24 height=96 width=160 testId=\"list\"\n      for i in range(120) key=i\n        view height={height} testId=`item-${{i}}`\n")
    }
    let moves = [
        Input::Scroll(ScrollMotion::By(24.)),
        Input::Scroll(ScrollMotion::Offset(1056.)),
        Input::Scroll(ScrollMotion::End),
        Input::Scroll(ScrollMotion::Start),
    ];
    compare(&source("24.125"), &moves).unwrap();
    let fractional = source("24.1");
    let p = contract::compile(&fractional).unwrap();
    match CoreEngine::new(&p, 7, measured()) {
        Err(reason) => assert!(reason.contains("value.style.height"), "{reason}"),
        Ok(_) => compare(&fractional, &moves).unwrap(),
    }
}

#[test]
fn eager_list_offsets_follow_the_contents_at_a_collapsed_cross_size_and_visible_overflow() {
    let source = |width: u32, child: &str, overflow: &str| {
        format!("component App\n  view\n    column width=200 height=200\n      list listStyle=\"none\" testId=\"list\" width={width} height=40 overflow-y=\"{overflow}\"\n        view {child} height=120\n")
    };
    for overflow in ["visible", "clip"] {
        let p = contract::compile(&source(120, "width=24", overflow)).unwrap();
        let reason = CoreEngine::new(&p, 7, measured())
            .err()
            .expect("unreported eager extent");
        assert!(
            reason.contains("list.scroll-overflow") && reason.contains("vertical overflow"),
            "{reason}"
        );
    }
    let collapsed = contract::compile(&source(0, "", "auto")).unwrap();
    let reason = CoreEngine::new(&collapsed, 7, measured())
        .err()
        .expect("zero-area content");
    assert!(
        reason.contains("list.eager-cross-size") && reason.contains("positive width"),
        "{reason}"
    );
    for (width, child, overflow) in [
        (0, "width=24", "auto"),
        (120, "width=24", "hidden"),
        (120, "", "scroll"),
        (120, "", "auto"),
    ] {
        compare(
            &source(width, child, overflow),
            &[
                Input::Scroll(ScrollMotion::End),
                Input::Scroll(ScrollMotion::Start),
            ],
        )
        .unwrap_or_else(|e| panic!("{width} {child} {overflow}: {e}"));
    }
}

/// A list whose key subtracts and whose rows read remainder and each ordered comparison
/// publishes, scrolls and takes an appended row alike on both engines. Mounted whole, a
/// row shows a child by each comparison; a windowed row holds no conditional region
/// (`list.row-regions`), so its text and label are chosen by them.
#[test]
fn a_list_keyed_and_shown_by_subtraction_remainder_and_ordering_agrees() {
    use ScrollMotion::{End, Start};
    let inputs = [
        Input::Scroll(End),
        Input::Edit("more"),
        Input::Scroll(End),
        Input::Scroll(Start),
    ];
    let items: Vec<String> = (0..8).map(|n| format!("Item(n={n})")).collect();
    let whole = format!("          view height={ROW} testId=`row-${{item.n}}`\n            if item.n >= 2\n              view height=6 width=6 testId=`from-two-${{item.n}}`\n            if item.n % 3 < 1\n              view height=6 width=6 testId=`third-${{item.n}}`\n            if item.n <= 4\n              view height=6 width=6 testId=`to-four-${{item.n}}`\n");
    let windowed = format!("          text (item.n >= 2 ? \"shown\" : \"low\") height={ROW} testId=`row-${{item.n}}` aria-label=(item.n % 3 < 1 ? \"third\" : item.n <= 4 ? \"to four\" : \"past\")\n");
    for (mode, rows) in [
        ("", whole),
        (" virtualized=true estimated-item-height=24", windowed),
    ] {
        let source = format!(
            "shape Item\n  n: number\n\ncomponent App\n  state items = [{}]\n  action more\n    items = items.concat([Item(n=items.length)])\n  view\n    column\n      list listStyle=\"none\"{mode} height={PORT} width=120 testId=\"list\"\n        for item, i in items key=(i - 1)\n{rows}      button aria-label=\"edit\" height=24 testId=\"more\" press=more\n",
            items.join(", ")
        );
        compare(&source, &inputs).unwrap_or_else(|why| panic!("{mode:?}: {why}\n{source}"));
    }
}

#[path = "lists/edges.rs"]
mod edges;
#[path = "lists/family.rs"]
mod family;

#[path = "lists/work.rs"]
mod work;

#[path = "lists/retained.rs"]
mod retained;

#[test]
fn review_resize_reflows_synthetic_list_wrappers_beside_stacking_content() {
    let plan = contract::compile(
        r#"component App
  state rows = range(16)
  view
    column
      list listStyle="none" virtualized=true estimated-item-height=24 height=96 width="100%" testId="list"
        for i in rows key=i
          view height=24 width="100%" testId=`row-${i}`
      view opacity=0.5 width=32 height=24
"#,
    )
    .unwrap();
    let (mut host, _) = hosts(&plan, false).unwrap();
    host.engine.open("/").unwrap();
    assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
    let row = generated::find(&mut host, "row-0").unwrap();
    assert_eq!(host.scene.item(row).unwrap().node.width, VIEWPORT.width);
    assert_eq!(
        host.engine.resize(Viewport {
            width: 240.,
            ..VIEWPORT
        }),
        Verdict::Accepted
    );
    assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
    assert_eq!(host.scene.item(row).unwrap().node.width, 240.);
}
