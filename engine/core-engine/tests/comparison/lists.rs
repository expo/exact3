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

fn list_hosts(p: &Plan) -> Result<(Host<CoreEngine<'_>>, Host<Interim>), String> {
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
            &format!("component App\n  view\n    list appearance=\"none\" height=96 width=120 testId=\"list\"\n{rows}\n"),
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
        "component App\n  state rows = range({n})\n  state edges = 0\n  state divisor = 1\n  action reached\n    edges = edges + 1 / divisor\n  action fail\n    divisor = 0\n  action repair\n    divisor = 1\n  action append\n    rows = rows.concat([{}])\n{actions}  view\n    column\n      list appearance=\"none\" virtualized=true estimated-item-height={ROW} height={PORT} width=120 reach-margin=\"{margin}\" reachend=reached testId=\"list\"\n        for i in rows key=i\n          view height={h} testId=`row-${{i}}`\n      text `${{edges}}` height=24 testId=\"edges\"\n{buttons}      button aria-label=\"edit\" height=24 testId=\"fail\" press=fail\n      button aria-label=\"edit\" height=24 testId=\"repair\" press=repair\n      button aria-label=\"edit\" height=24 testId=\"append\" press=append\n",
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
      list appearance="none" virtualized=true estimated-item-height=24 height="50%" width="100%" testId="list"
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
      list appearance="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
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
        let admission = exact_core_link::admit(&p).unwrap();
        assert!(
            admission.missing.contains_key(key),
            "{key}: {:?}",
            admission.missing
        );
        let reason = exact_core_plan::require_supported::<{ u16::MAX }>(&admission).unwrap_err();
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
        (
            "scrollFollowEnd=true",
            "list.window-policy",
            "default scroll origin",
        ),
        ("padding-top=8", "list.window-insets", "inside each row"),
    ] {
        check(&format!("component App\n  view\n    list appearance=\"none\" virtualized=true height=96 width=120 {opt}\n      for i in range(100) key=i\n        view width=24 height=24\n"),key,repair);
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
    check("component App\n  state shown = true\n  view\n    view\n      if shown\n        list virtualized=true height=96\n          for i in range(32) key=i\n            view height=24\n","list.window-template","one outer keyed loop");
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
    for motion in [ScrollMotion::End, ScrollMotion::Start] {
        assert_eq!(
            step(&mut reference, Input::Scroll(motion)),
            Verdict::Accepted
        );
        assert_eq!(step(&mut core, Input::Scroll(motion)), Verdict::Accepted);
        run.checkpoint("window", &mut core, &mut reference);
        assert_eq!(run.class(), 0, "{:?}", run.every);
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
      list appearance="none" virtualized=true estimated-item-height=1000000 height=96 width=160 testId="list"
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
fn an_intrinsic_text_row_cannot_move_a_window_by_a_rounded_line() {
    let source = "component App\n  view\n    list appearance=\"none\" virtualized=true height=96 width=160\n      for i in range(40) key=i\n        view\n          text \"row\" testId=`item-${i}`\n";
    compare(
        &source
            .replace("text \"row\"", "text \"row\" height=24")
            .replace("width=160", "width=160 testId=\"list\""),
        &[
            Input::Scroll(ScrollMotion::End),
            Input::Scroll(ScrollMotion::Start),
        ],
    )
    .unwrap();
    let p = contract::compile(source).unwrap();
    let mut reference = reference_host(&p).unwrap();
    reference.engine.open("/").unwrap();
    reference.receive().unwrap();
    let first = generated::find(&mut reference, "item-0").unwrap();
    let height = reference.scene.item(first).unwrap().node.height;
    assert_ne!((height * 64.).fract(), 0., "{height}");
    let reason = CoreEngine::new(&p, 7, measured())
        .err()
        .expect("off-grid text determines the extent");
    assert!(
        reason.contains("list.intrinsic-row-height") && reason.contains("row height"),
        "{reason}"
    );
}

#[test]
fn a_fractional_row_does_not_accumulate_rounding_across_the_window() {
    fn source(height: &str) -> String {
        format!("component App\n  view\n    list appearance=\"none\" virtualized=true estimated-item-height=24 height=96 width=160 testId=\"list\"\n      for i in range(120) key=i\n        view height={height} testId=`item-${{i}}`\n")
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
        format!("component App\n  view\n    column width=200 height=200\n      list appearance=\"none\" testId=\"list\" width={width} height=40 overflow-y=\"{overflow}\"\n        view {child} height=120\n")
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

#[path = "lists/edges.rs"]
mod edges;
#[path = "lists/family.rs"]
mod family;

#[path = "lists/work.rs"]
mod work;
