use super::*;

/// The text, size and width a size-only measurer reads from a styled request.
pub(crate) fn sized(r: &exact_scene::text::Measurement<'_>) -> (String, f32, f32) {
    let width = match r.width {
        exact_kernel::AxisOffer::Definite(w) => w,
        exact_kernel::AxisOffer::MinContent => 0.,
        exact_kernel::AxisOffer::MaxContent => f32::INFINITY,
    };
    let text = r.runs.iter().map(|run| run.text.as_ref()).collect();
    (text, r.runs[0].style.font_size, width)
}

/// A grid measurer for the crate's own tests: half the size per character, one size a line.
pub(crate) fn test_host(viewport: Viewport) -> HostInputs {
    struct Grid;
    impl exact_scene::text::StyledPlatform for Grid {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let (text, size, width) = sized(r);
            let advance = size / 2.;
            let wrap = ((width / advance).floor() as usize).max(1);
            let (mut widest, mut lines) = (0, 0);
            for line in text.split('\n') {
                let n = line.chars().count();
                widest = widest.max(n.min(wrap));
                lines += n.max(1).div_ceil(wrap);
            }
            Metrics::new(
                (advance * widest as f32).min(width),
                size * lines as f32,
                size - size / 4.,
            )
        }
    }
    HostInputs {
        viewport,
        platform: Box::new(Grid),
        column: exact_kernel::style::metrics::Column::Web,
    }
}

use std::time::Instant;

/// Rows the adapter reads from the core: the reader's and the pending delta's.
fn observed_reads(engine: &CoreEngine<'_>) -> u64 {
    let counters = engine.session.as_ref().unwrap().core().counters();
    counters.reader_row_reads + counters.delta_row_reads
}

/// A revision built in place equals a cold projection of the same state.
fn in_place_equals_rebuild(engine: &mut CoreEngine<'_>) {
    let session = engine.session.as_ref().unwrap();
    let mut numbers = engine.numbers.clone();
    let cold = engine
        .sites
        .project(session.core(), &engine.entries, &mut numbers)
        .unwrap();
    assert_eq!(engine.last.as_ref().unwrap().tables, cold.tables);
}

fn accept(reads: u64, expected: u64) -> Result<(), String> {
    if reads == expected {
        Ok(())
    } else {
        Err(format!(
            "adapter read {reads} reader rows, expected {expected}"
        ))
    }
}

#[test]
fn host_work_bounds_cover_cold_blocked_idle_and_recovery() {
    for rows in [8, 64] {
        let source = format!(
            "component App\n  view\n    view\n{}",
            "      text \"retained\"\n".repeat(rows - 1)
        );
        let plan = contract::compile(&source).unwrap();
        let viewport = Viewport {
            width: 320.,
            height: 640.,
            font: 16.,
        };
        let mut engine = CoreEngine::new(&plan, 7, test_host(viewport)).unwrap();
        engine.open("/").unwrap();
        let timed = |e: &mut CoreEngine<'_>, name, expected, operation: fn(&mut CoreEngine<'_>)| {
            let before = observed_reads(e);
            let start = Instant::now();
            operation(e);
            let reads = observed_reads(e) - before;
            let micros = start.elapsed().as_micros();
            println!("{rows} nodes, {name}: {reads} reads in {micros} us");
            accept(reads, expected).unwrap();
        };
        timed(&mut engine, "cold", rows as u64, |e| {
            assert!(e.take_revision().unwrap().is_some());
        });
        timed(&mut engine, "blocked", 0, |e| {
            assert!(e.take_revision().unwrap().is_none());
        });
        engine.seed = Seed::BlockedWalk;
        let before = observed_reads(&engine);
        let start = Instant::now();
        assert!(engine.take_revision().unwrap().is_none());
        engine.seed = Seed::None;
        let seeded = observed_reads(&engine) - before;
        let failure = accept(seeded, 0).unwrap_err();
        assert_eq!(seeded, rows as u64);
        println!(
            "{rows} nodes, blocked-walk seed in {} us: {failure}",
            start.elapsed().as_micros()
        );
        timed(&mut engine, "refusal", 0, |e| {
            assert_eq!(
                e.refuse(Acknowledgement::new(7, 1, e.generation)),
                Verdict::Accepted
            );
        });
        timed(&mut engine, "recovery", rows as u64, |e| {
            assert_eq!(e.take_revision().unwrap().unwrap().header.whole, 1);
        });
        timed(&mut engine, "acknowledgement", 0, |e| {
            assert_eq!(
                e.acknowledge(Acknowledgement::new(7, 2, e.generation)),
                Verdict::Accepted
            );
        });
        timed(&mut engine, "idle", 0, |e| {
            assert_eq!(e.run(), Verdict::Idle);
            assert_eq!(
                e.resize(Viewport {
                    width: 320.,
                    height: 640.,
                    font: 16.
                }),
                Verdict::Accepted
            );
            assert!(e.take_revision().unwrap().is_none());
        });
    }
}

#[test]
fn a_changed_label_reaches_the_host_at_one_node() {
    for nodes in [8, 64] {
        let source = format!("component App\n  state name = \"#112233\"\n  action edit(value: string)\n    name = value\n  view\n    view\n      text \"edit\" testId=\"edit\" input=edit aria-label=name\n{}", "      text \"retained\" aria-label=\"retained\"\n".repeat(nodes - 2));
        let plan = contract::compile(&source).unwrap();
        let mut outputs = Vec::new();
        for seed in [false, true] {
            let mut host = CoreEngine::new(
                &plan,
                1,
                test_host(Viewport {
                    width: 320.,
                    height: 640.,
                    font: 16.,
                }),
            )
            .unwrap();
            host.open("/").unwrap();
            let mut scene = exact_scene::Snapshot::default();
            let cold = host.take_revision().unwrap().unwrap();
            scene.apply(&cold).unwrap();
            assert_eq!(
                host.acknowledge(Acknowledgement::new(
                    1,
                    cold.header.revision,
                    cold.header.generation
                )),
                Verdict::Accepted
            );
            let Answered::Node(Some(node)) = host
                .sync(Question::Find {
                    test_id: "edit".into(),
                })
                .unwrap()
            else {
                panic!("missing editor")
            };
            assert_eq!(
                host.post(Event::Text {
                    node,
                    text: "#345678".into()
                }),
                Verdict::Queued
            );
            assert_eq!(host.run(), Verdict::Accepted);
            if seed {
                host.seed = Seed::FullProjection;
            }
            let before = observed_reads(&host);
            let start = Instant::now();
            let mut edit = host.take_revision().unwrap().unwrap();
            let visits = observed_reads(&host) - before;
            println!(
            "{nodes} nodes, changed label, seed {seed}: {visits} rows read, {} label row in {} us",
            edit.labels.len(),
            start.elapsed().as_micros()
        );
            // The seed is refused on the count alone: its revision is the same.
            assert_eq!(accept(visits, 1).is_ok(), !seed);
            in_place_equals_rebuild(&mut host);
            assert_eq!(edit.header.whole, 0);
            assert_eq!(edit.labels.len(), 1);
            assert_eq!(edit.labels[0].node, node);
            scene.apply(&edit).unwrap();
            assert_eq!(scene.row::<exact_scene::Label>(node).unwrap().1, "#345678");
            assert_eq!(scene.tables().sides.labels.len(), nodes - 1);
            edit.header.generation = 0;
            outputs.push(format!("{edit:?}"));
        }
        assert_eq!(outputs[0], outputs[1]);
    }
}

#[test]
fn scroll_reports_do_not_read_the_retained_children() {
    for count in [8, 64] {
        let source = format!(
            "component App\n  view\n    view\n      scroll testId=\"port\" height=40\n{}",
            "        view height=10\n".repeat(count)
        );
        let mut plan = contract::compile(&source).unwrap();
        let mut bindings = Vec::new();
        for node in plan.nodes.to_mut() {
            let start = bindings.len() as u32;
            bindings.extend(
                node.bindings
                    .iter()
                    .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                    .filter(|b| {
                        b.kind == exact_plan::BindingKind::Prop
                            || b.id == exact_kernel::generated::StyleId::Height as u16
                    }),
            );
            node.bindings = exact_plan::BindingsRange {
                start,
                len: bindings.len() as u32 - start,
            };
        }
        *plan.bindings.to_mut() = bindings;
        let mut host = CoreEngine::new(
            &plan,
            7,
            test_host(Viewport {
                width: 320.,
                height: 640.,
                font: 16.,
            }),
        )
        .unwrap();
        host.open("/").unwrap();
        let rev = host.take_revision().unwrap().unwrap();
        assert_eq!(
            host.acknowledge(Acknowledgement::new(
                7,
                rev.header.revision,
                rev.header.generation
            )),
            Verdict::Accepted
        );
        let Ok(Answered::Node(Some(node))) = host.sync(Question::Find {
            test_id: "port".into(),
        }) else {
            panic!("missing scroll")
        };
        for seed in [false, true] {
            let before = observed_reads(&host);
            let start = Instant::now();
            if seed {
                host.seed = Seed::ChildWalk;
            }
            assert_eq!(
                host.post(Event::Scroll {
                    node,
                    motion: ScrollMotion::End,
                    position: None
                }),
                Verdict::Queued
            );
            assert_eq!(host.run(), Verdict::Accepted);
            let reads = observed_reads(&host) - before;
            let Cause::Event(Event::Scroll {
                position: Some(pos),
                ..
            }) = host.turns.last().unwrap().cause
            else {
                panic!("missing position")
            };
            assert_eq!(pos.maximum, (count * 10 - 40) as f64);
            assert_eq!(pos.offset, pos.maximum);
            println!(
                "{count} children, scroll seed {seed}: {reads} reader rows in {:?}",
                start.elapsed()
            );
            assert_eq!(reads <= 1, !seed, "at most the target row");
        }
    }
}

/// Declared in the awaited record (`host.shown-route-walk`): after an unpublished route
/// change a shown input's target is checked against a fresh projection of every node.
#[test]
fn a_shown_input_after_an_unpublished_route_change_reads_every_node() {
    for nodes in [8, 64] {
        let source = format!(
            "routes nav\n  home \"/\"\n  detail \"/items/:id\"\ncomponent App\n  state v = \"\"\n  action edit(x: string)\n    v = x\n  view\n    view\n      input value=v input=edit aria-label=\"field\" testId=\"field\"\n{}",
            "      text \"retained\"\n".repeat(nodes - 2)
        );
        let plan = contract::compile(&source).unwrap();
        let viewport = Viewport {
            width: 320.,
            height: 640.,
            font: 16.,
        };
        let mut host = CoreEngine::new(&plan, 7, test_host(viewport)).unwrap();
        host.open("/").unwrap();
        let cold = host.take_revision().unwrap().unwrap();
        let h = cold.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(host.acknowledge(shown), Verdict::Accepted);
        host.open("/items/1").unwrap();
        let Ok(Answered::Node(Some(node))) = host.sync(Question::Find {
            test_id: "field".into(),
        }) else {
            panic!("missing field")
        };
        let before = observed_reads(&host);
        let input = Box::new(Event::Text {
            node,
            text: "x".into(),
        });
        let event = Event::Shown {
            revision: h.revision,
            generation: 1,
            input,
        };
        assert_eq!(host.post(event), Verdict::Queued);
        assert_eq!(host.run(), Verdict::Accepted);
        let reads = observed_reads(&host) - before;
        println!("{nodes} nodes, shown input after a route change: {reads} rows read");
        assert!(reads >= nodes as u64, "{reads}");
    }
}

/// Each property-only revision built in place equals a cold projection of the same state.
#[test]
fn delta_built_revisions_equal_a_cold_projection() {
    let source = r#"component App
  state label = "first"
  state role = "status"
  state words = "short"
  state level = 2
  state value = "typed"
  action edit(v: string)
    label = v
    role = v == "b" ? "heading" : "status"
    words = v == "b" ? "a much longer line that wraps across the narrow viewport width" : v
    level = v == "c" ? 3 : 2
    value = v
  view
    view
      text "edit" input=edit testId="edit"
      text words role=role aria-label=label aria-level=level testId="target"
      input value=value aria-label="field"
      text "after"
"#;
    let plan = contract::compile(source).unwrap();
    let viewport = Viewport {
        width: 120.,
        height: 640.,
        font: 16.,
    };
    let mut host = CoreEngine::new(&plan, 7, test_host(viewport)).unwrap();
    host.open("/").unwrap();
    let mut scene = exact_scene::Snapshot::default();
    let present = |host: &mut CoreEngine<'_>, scene: &mut exact_scene::Snapshot| {
        let revision = host.take_revision().unwrap().unwrap();
        scene.apply(&revision).unwrap();
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(host.acknowledge(shown), Verdict::Accepted);
        revision.header.whole
    };
    present(&mut host, &mut scene);
    let Ok(Answered::Node(Some(edit))) = host.sync(Question::Find {
        test_id: "edit".into(),
    }) else {
        panic!("missing editor")
    };
    for value in ["a", "b", "c", "", "d"] {
        let text = Event::Text {
            node: edit,
            text: value.into(),
        };
        assert_eq!(host.post(text), Verdict::Queued);
        assert_eq!(host.run(), Verdict::Accepted, "{value}");
        let updates = host.session.as_ref().unwrap().core().pending_updates();
        assert!(updates.is_some(), "{value} changes properties only");
        assert_eq!(present(&mut host, &mut scene), 0, "{value}");
        in_place_equals_rebuild(&mut host);
        let mut cold = CoreEngine::new(&plan, 7, test_host(viewport)).unwrap();
        cold.open("/").unwrap();
        let typed = Event::Text {
            node: edit,
            text: value.into(),
        };
        cold.post(typed);
        cold.run();
        let mut fresh = exact_scene::Snapshot::default();
        fresh
            .apply(&cold.take_revision().unwrap().unwrap())
            .unwrap();
        assert_eq!(scene.tables(), fresh.tables(), "{value}");
    }
}

#[test]
fn a_moved_row_republishes_only_the_rows_whose_published_frame_changes() {
    struct Grid;
    impl exact_scene::text::StyledPlatform for Grid {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
            let (text, ..) = sized(r);
            Metrics::new(10., 24. * text.len().max(1) as f32, 20.)
        }
    }
    for following in [8, 64] {
        let source = format!(
            "component App\n  state label = \"a\"\n  action edit(value: string)\n    label = value\n  view\n    column\n      text label input=edit testId=\"edit\"\n{}",
            "      view height=10\n        view height=4\n        view height=6\n".repeat(following)
        );
        let plan = contract::compile(&source).unwrap();
        for seed in [false, true] {
            let viewport = Viewport {
                width: 320.,
                height: 640.,
                font: 16.,
            };
            let host_inputs = HostInputs {
                viewport,
                platform: Box::new(Grid),
                column: exact_kernel::style::metrics::Column::Web,
            };
            let mut host = CoreEngine::new(&plan, 1, host_inputs).unwrap();
            host.open("/").unwrap();
            let cold = host.take_revision().unwrap().unwrap();
            let h = cold.header;
            host.acknowledge(Acknowledgement::new(1, h.revision, h.generation));
            let Answered::Node(Some(node)) = host
                .sync(Question::Find {
                    test_id: "edit".into(),
                })
                .unwrap()
            else {
                panic!("missing editor")
            };
            let text = Event::Text {
                node,
                text: "ab".into(),
            };
            assert_eq!(host.post(text), Verdict::Queued);
            assert_eq!(host.run(), Verdict::Accepted);
            let before = host.last.as_ref().unwrap().tables.items.clone();
            let start = Instant::now();
            if seed {
                // The adapter's in-place update, given a frame that is new at every call, so
                // every visited row reads as moved.
                let core = host.session.as_ref().unwrap().core();
                let updates = core.pending_updates().unwrap();
                let calls = std::cell::Cell::new(0u32);
                let frame = |_: &_| {
                    calls.set(calls.get() + 1);
                    [calls.get() as f32; 4]
                };
                let mut numbers = host.numbers.clone();
                let last = host.last.as_ref().unwrap();
                let next = host.sites.update(core, &mut numbers, last, updates, frame);
                host.last = Some(next.unwrap());
            } else {
                host.take_revision().unwrap().unwrap();
            }
            let elapsed = start.elapsed();
            let last = host.last.as_ref().unwrap();
            let changed = before
                .iter()
                .zip(&last.tables.items)
                .filter(|(a, b)| a != b)
                .count();
            let republished = last.rows.republished();
            println!(
                "{following} following subtrees, seed {seed}: {republished} rows republished, {changed} changed, in {} us",
                elapsed.as_micros()
            );
            // The edited text, its moved siblings and the column; the root fills the viewport.
            assert_eq!(changed, following + 2);
            assert_eq!(republished == changed, !seed);
            if !seed {
                in_place_equals_rebuild(&mut host);
            }
        }
    }
}
