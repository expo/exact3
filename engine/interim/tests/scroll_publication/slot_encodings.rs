use super::*;

#[test]
fn recorded_turns_count_slot_encodings() {
    let failures = encoding_budget(false);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_layout_commit_encodes_only_written_slots_on_the_next_turn() {
    let failures = layout_encoding_budget(false);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn uncached_slot_encodings_exceed_the_layout_turn_budget() {
    let failures = layout_encoding_budget(true);
    assert_eq!(failures.len(), 18, "{failures:?}");
    assert_eq!(
        failures[0],
        "4 slots quiet scroll after font encoded [8, 20], expected [0, 0]"
    );
    println!("uncached layout seed refused: {}", failures.join("\n"));
}

#[test]
#[ignore = "awaits a digest of the kept slots"]
fn idle_slot_retention_is_bounded_by_slot_count() {
    let mut failures = Vec::new();
    let mut check = |label: &str, engine: Imaged, slots| {
        let [retained, json, heap] = engine.retained_slot_storage();
        assert_eq!(retained, slots);
        println!("{label} after open: {json} B of JSON, {heap} B of heap capacity");
        let budget = slots * 2 * size_of::<u64>();
        if heap > budget {
            failures.push(format!(
                "{label} holds {heap} B of heap capacity; the digest budget is {budget} B"
            ));
        }
    };
    for slots in [4, 16, 64] {
        let engine = fixture_with_slots(20, false, false, "Mark", slots - 4);
        check(&format!("{slots} slots"), engine, slots);
    }

    let source = format!(
        "component App\n  state payload = \"{}\"\n  view\n    text \"Ready\"\n",
        "x".repeat(1 << 20)
    );
    check("one 1 MiB slot", image_fixture(&source), 1);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn layout_encoding_budget(uncached: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for slots in [4, 16, 64] {
        for (change, viewport, reads_viewport) in [
            (
                "font",
                Viewport {
                    width: 320.,
                    height: 240.,
                    font: 22.,
                },
                false,
            ),
            (
                "viewport",
                Viewport {
                    width: 320.,
                    height: 260.,
                    font: 16.,
                },
                true,
            ),
        ] {
            for write in [false, true] {
                let source = list_source(20, false, false, "Mark", slots - 4, reads_viewport);
                let mut engine = image_fixture(&source);
                if uncached {
                    engine.seed_uncached_slots();
                }
                assert!(publish::<true>(&mut engine, None).is_some());
                let list = node(&mut engine, "list");
                let mark = node(&mut engine, "mark");
                assert_eq!(report::<true>(&mut engine, list, 201.), Verdict::Accepted);
                assert!(publish::<true>(&mut engine, None).is_some());
                engine.take_slot_work();
                let from = engine.next_turn_index();
                assert_eq!(engine.resize(viewport), Verdict::Accepted);
                assert!(publish::<true>(&mut engine, None).is_some());
                assert_eq!(engine.turns(from).len(), 0);
                assert_eq!(engine.take_slot_work(), [0; 2]);

                if write {
                    let start = Instant::now();
                    assert_eq!(
                        send(&mut engine, Event::Press { node: mark }),
                        Verdict::Accepted
                    );
                    check_work(
                        &mut failures,
                        &engine,
                        slots,
                        &format!("press after {change}"),
                        start,
                        [0, 0],
                    );
                    let turns = engine.turns(from);
                    assert_eq!(turns.len(), 1);
                    assert_eq!(turns[0].writes.len(), 1);
                    assert_eq!(turns[0].writes[0].value, "true");
                } else {
                    for (offset, step, expected) in [
                        (202., format!("quiet scroll after {change}"), [0; 2]),
                        (203., format!("later quiet scroll after {change}"), [0; 2]),
                    ] {
                        let start = Instant::now();
                        assert_eq!(report::<true>(&mut engine, list, offset), Verdict::Accepted);
                        check_work(&mut failures, &engine, slots, &step, start, expected);
                        assert!(publish::<true>(&mut engine, None).is_none());
                    }
                    let turns = engine.turns(from);
                    assert_eq!(turns.len(), 2);
                    assert!(turns.iter().all(|turn| turn.writes.is_empty()));
                }
            }
        }
    }
    failures
}

fn check_work(
    failures: &mut Vec<String>,
    engine: &Interim,
    slots: usize,
    step: &str,
    start: Instant,
    expected: [usize; 2],
) {
    let elapsed = start.elapsed().as_micros();
    let counts = engine.take_slot_work();
    println!("{slots} slots | {step} | {counts:?} | {elapsed} µs");
    if counts != expected {
        failures.push(format!(
            "{slots} slots {step} encoded {counts:?}, expected {expected:?}"
        ));
    }
}

#[test]
fn a_posted_quiet_scroll_encodes_no_slots_without_a_companion() {
    for slots in [4, 64] {
        let mut fixture = fixture_with_slots(20, false, true, "Mark", slots - 4);
        let scrollers = [node(&mut fixture, "list"), node(&mut fixture, "other")];
        let mut engine = fixture.engine;
        let scroll = |engine: &mut Interim, node, offset| {
            let event = Event::Scroll {
                node,
                motion: ScrollMotion::Offset(offset),
                position: None,
            };
            assert_eq!(engine.post(event), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        };
        for node in scrollers {
            scroll(&mut engine, node, 201.);
        }
        engine.take_slot_work();
        let start = Instant::now();
        for node in scrollers {
            scroll(&mut engine, node, 202.);
        }
        let counts = engine.take_slot_work();
        println!(
            "{slots} slots | two posted quiet scrolls | {counts:?} | {} µs",
            start.elapsed().as_micros()
        );
        assert_eq!(counts, [0; 2]);
    }
}

#[test]
fn uncached_slot_encodings_exceed_the_turn_budget() {
    let failures = encoding_budget(true);
    assert_eq!(failures.len(), 18, "{failures:?}");
    assert_eq!(
        failures[0],
        "4 slots quiet scroll encoded [8, 20], expected [0, 0]"
    );
    println!("uncached seed refused: {}", failures.join("\n"));
}

fn encoding_budget(uncached: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for slots in [4, 16, 64] {
        let mut engine = fixture_with_slots(20, false, false, "Mark", slots - 4);
        if uncached {
            engine.engine.seed_uncached_slots();
        }
        assert!(publish::<true>(&mut engine, None).is_some());
        let list = node(&mut engine, "list");
        let mark = node(&mut engine, "mark");
        let field = node(&mut engine, "field");
        let abort = node(&mut engine, "abort");
        assert_eq!(report::<true>(&mut engine, list, 201.), Verdict::Accepted);
        assert!(publish::<true>(&mut engine, None).is_some());
        for (step, event, verdict, writes, changed_bytes) in [
            ("quiet scroll", None, Verdict::Accepted, 0, 0),
            (
                "press",
                Some(Event::Press { node: mark }),
                Verdict::Accepted,
                1,
                4,
            ),
            (
                "field",
                Some(Event::Text {
                    node: field,
                    text: "Draft".into(),
                }),
                Verdict::Accepted,
                1,
                7,
            ),
            (
                "timer",
                Some(Event::Clock { by_ms: Some(10.) }),
                Verdict::Accepted,
                1,
                1,
            ),
            (
                "refusal",
                Some(Event::Scroll {
                    node: mark,
                    motion: ScrollMotion::Offset(0.),
                    position: None,
                }),
                Verdict::AppRefused,
                0,
                0,
            ),
            (
                "abort",
                Some(Event::Press { node: abort }),
                Verdict::CommitRefused,
                0,
                0,
            ),
        ] {
            engine.take_slot_work();
            let from = engine.next_turn_index();
            let start = Instant::now();
            let actual = match event {
                Some(event) => send(&mut engine, event),
                None => report::<true>(&mut engine, list, 202.),
            };
            let elapsed = start.elapsed().as_micros();
            let counts = engine.take_slot_work();
            println!("{slots} slots | {step} | {counts:?} | {elapsed} µs");
            assert_eq!(actual, verdict, "{step}");
            let turns = engine.turns(from);
            assert_eq!(turns.len(), 1, "{step}");
            assert_eq!(turns[0].writes.len(), writes, "{step}");
            let expected = [0; 2];
            assert_eq!(
                engine.take_slot_work(),
                [writes, changed_bytes],
                "{step} export"
            );
            if counts != expected {
                failures.push(format!(
                    "{slots} slots {step} encoded {counts:?}, expected {expected:?}"
                ));
            }
        }
    }
    failures
}
