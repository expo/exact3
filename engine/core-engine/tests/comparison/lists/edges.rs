//! An edge action can replace the very geometry that brought the port to the edge.
use super::*;

#[derive(Debug, PartialEq)]
struct Window {
    journal: Option<ScrollPosition>,
    extent: f32,
    keys: Vec<usize>,
    spacers: Vec<(usize, f32)>,
}

fn window(host: &mut Host<impl Engine + Deadlines>) -> Window {
    let list = generated::find(host, "list").unwrap();
    let children = host.scene.item(list).unwrap().children.clone();
    let ids: BTreeMap<_, _> = (0..64)
        .filter_map(|k| generated::find(host, &format!("row-{k}")).map(|id| (id, k)))
        .collect();
    let mut keys = Vec::new();
    let mut spacers = Vec::new();
    let mut extent = 0.;
    for (position, id) in children.iter().enumerate() {
        let item = host.scene.item(*id).unwrap();
        extent += item.node.height;
        if let Some(child) = item.children.first() {
            keys.push(ids[child]);
        } else {
            spacers.push((position, item.node.height));
        }
    }
    let journal = host.engine.turns(0).iter().rev().find_map(|turn| {
        if let Cause::Event(Event::Scroll { position, .. }) = turn.cause {
            position
        } else {
            None
        }
    });
    Window {
        journal,
        extent,
        keys,
        spacers,
    }
}

#[test]
fn drawn_edge_actions_settle_the_changed_rows_at_start_and_end() {
    let mut differences = Vec::new();
    for motion in [ScrollMotion::End, ScrollMotion::Start] {
        let margin = if matches!(motion, ScrollMotion::Start) {
            "0px 2000%"
        } else {
            "0px"
        };
        for (kind, change) in [
            ("height", ""),
            ("append", "rows.concat([32, 33])"),
            ("remove", "rows.slice(0, 24)"),
            ("replace", "[40, 41, 42, 43, 44, 45]"),
        ] {
            let height = if kind == "height" {
                "(edges == 0 ? 24 : 48)"
            } else {
                "24"
            };
            let mut src = document(32, margin, false, 0).replace(
                "view height=24 testId=`row-",
                &format!("view height={height} testId=`row-"),
            );
            if !change.is_empty() {
                src = src.replace(
                    "edges = edges + 1 / divisor",
                    &format!(
                        "rows = edges == 0 ? {change} : rows\n    edges = edges + 1 / divisor"
                    ),
                );
            }
            let plan = contract::compile(&src).unwrap();
            let (mut core, mut reference) = list_hosts(&plan).unwrap();
            let mut run = Run::default();
            open(&mut run, &mut core, &mut reference);
            assert_eq!(window(&mut core), window(&mut reference));
            for (index, (input, expected)) in [
                (Input::Edit("fail"), Verdict::Accepted),
                (Input::Scroll(motion), Verdict::CommitRefused),
                (Input::Edit("repair"), Verdict::Accepted),
                (Input::Scroll(motion), Verdict::Accepted),
                (Input::Scroll(motion), Verdict::Accepted),
            ]
            .into_iter()
            .enumerate()
            {
                let a = step(&mut core, input);
                let b = step(&mut reference, input);
                assert_eq!((a, b), (expected, expected), "{motion:?} {kind} {input:?}");
                let label = format!("{motion:?} {kind} {index} {input:?}");
                run.checkpoint(&label, &mut core, &mut reference);
                let (a, b) = (window(&mut core), window(&mut reference));
                if index == 3 && kind == "height" && matches!(motion, ScrollMotion::End) {
                    assert_eq!(
                        b.journal,
                        Some(ScrollPosition {
                            offset: 864.,
                            maximum: 864.
                        })
                    );
                    assert_eq!(b.keys, (28..32).collect::<Vec<_>>());
                    assert_eq!(b.spacers, [(0, 768.)]);
                }
                if a != b || run.class() != 0 {
                    differences.push(format!(
                        "{label}: core {a:?}, current {b:?}, first {:?}",
                        run.other
                    ));
                    break;
                }
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn paging_on_every_end_with_underestimated_rows_stops_in_one_host_scroll() {
    let source = document(32, "0px", false, 0)
        .replace("view height=24 testId=`row-", "view height=48 testId=`row-")
        .replace(
            "edges = edges + 1 / divisor",
            "rows = rows.concat([rows.length, rows.length + 1])\n    edges = edges + 1",
        );
    let plan = contract::compile(&source).unwrap();
    let (mut core, mut current) = list_hosts(&plan).unwrap();
    open(&mut Run::default(), &mut core, &mut current);
    fn reading<E: Engine + Deadlines>(
        host: &mut Host<E>,
    ) -> (Verdict, usize, Option<ScrollPosition>, f32, Vec<usize>) {
        let verdict = step(host, Input::Scroll(ScrollMotion::End));
        host.receive().unwrap();
        let node = generated::find(host, "edges").unwrap();
        let Ok(Answered::Texts(edges)) = host.engine.sync(Question::Text { node }) else {
            panic!("edge count")
        };
        let list = generated::find(host, "list").unwrap();
        let item = host.scene.item(list).unwrap();
        let extent = item
            .children
            .iter()
            .map(|id| host.scene.item(*id).unwrap().node.height)
            .sum();
        let Cause::Event(Event::Scroll { position, .. }) =
            host.engine.turns(0).pop().unwrap().cause
        else {
            panic!("one scroll")
        };
        let actions = edges.join("").parse().unwrap();
        let count: usize = 32 + 2 * actions;
        let keys = (count.saturating_sub(32)..count)
            .filter(|i| generated::find(host, &format!("row-{i}")).is_some())
            .collect();
        (verdict, actions, position, extent, keys)
    }
    let at = core.engine.next_turn_index();
    let reference = reading(&mut current);
    eprintln!("continuous paging current {reference:?}");
    let observed = reading(&mut core);
    eprintln!("continuous paging core {observed:?}");
    assert_eq!(observed, reference);
    assert_eq!(
        (reference.0, reference.1, reference.2, reference.3),
        (Verdict::AppRefused, 5_000, None, 480_960.)
    );
    assert_eq!(reference.4, (10_027..10_032).collect::<Vec<_>>());
    assert_eq!(core.engine.refusal(at), Some("list.window-settlement"));
    #[cfg(debug_assertions)]
    {
        let node = generated::find(&mut current, "list").unwrap();
        let position = current.engine.probe_scroll_position(node).unwrap();
        println!("current retained position {position:?}");
        assert_eq!(
            position,
            ScrollPosition {
                offset: 480_816.,
                maximum: 480_864.
            }
        );
        let node = generated::find(&mut core, "list").unwrap();
        assert_eq!(core.engine.probe_window_position(node), Some(position));
    }
}
