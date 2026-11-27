use super::*;
use crate::admit;
use exact_core::scene_delta::StringProperty;

fn compile(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

pub(super) fn subtree_size(rows: &[exact_core::keyed::tree::Node<Value>]) -> usize {
    rows.iter()
        .map(|node| 1 + subtree_size(&node.children))
        .sum()
}

#[test]
fn slot_write_updates_the_scene_and_its_reader_only() {
    for size in [8, 64] {
        let mut source = String::from("component App\n");
        for i in 0..size {
            source.push_str(&format!("  state s{i} = \"old\"\n  derive d{i} = s{i}\n"));
        }
        source.push_str("  action change(v: string)\n    s0 = v\n  view\n    view\n");
        for i in 0..size {
            let handler = if i == 0 {
                " input=change testId=\"go\""
            } else {
                ""
            };
            source.push_str(&format!("      text d{i}{handler}\n"));
        }
        for seed in [false, true] {
            let plan = compile(&source);
            let missing = admit(&plan).unwrap().missing;
            assert!(missing.is_empty(), "{missing:?}");
            let mut s = crate::boot(&plan, 1, Default::default()).unwrap();
            let old = s.reader();
            let before = s.core().demand_counters();
            let start = std::time::Instant::now();
            let target = s.target("go").unwrap();
            let payload = Some(Value::str("new"));
            if seed {
                let (action, args, _) = s.invocation(target, EventKind::Input, payload).unwrap();
                s.action_with(action, &args, |turn, state| {
                    for cell in state.derives.iter().flatten().filter_map(|d| d.alias) {
                        turn.retain(cell, RootKind::Settlement)?;
                        turn.release(cell, RootKind::Settlement)?;
                    }
                    Ok(())
                })
                .unwrap();
            } else {
                s.dispatch(target, EventKind::Input, payload).unwrap();
            }
            let elapsed = start.elapsed();
            let after = s.core().demand_counters();
            let bodies = after.bodies_executed - before.bodies_executed;
            let marks = after.frontier_marks - before.frontier_marks;
            println!(
                "{size} slots, seed={seed}, {bodies} bodies, {marks} frontier marks, {elapsed:?}"
            );
            if cfg!(debug_assertions) {
                assert_eq!((bodies <= 1 && marks <= 1), !seed);
            }
            for i in 0..size {
                let want = if i == 0 { "new" } else { "old" };
                assert_eq!(s.slot(SlotsId(i)), Some(&Value::str(want)));
                assert_eq!(s.derive(exact_plan::DerivesId(i)), Some(&Value::str(want)));
                assert_eq!(s.reader().node_at(i + 1).unwrap().text, want);
                assert_eq!(old.node_at(i + 1).unwrap().text, "old");
            }
        }
    }
}

#[test]
fn abort_before_settlement_keeps_the_staged_scene_and_slot_private() {
    let p=compile("component App\n  state label = \"old\"\n  derive read = label\n  action change\n    label = \"next\"\n  view\n    text read\n");
    let mut s = crate::boot(&p, 7, Default::default()).unwrap();
    let old = s.reader();
    let first = s.take_revision().unwrap();
    s.acknowledge(first.epoch).unwrap();
    let failed = s.action_with(ActionsId(0), &[], |_, _| Err(CoreFault::BudgetExceeded));
    assert!(matches!(failed, Err(ActionError::Core(_))));
    assert_eq!(s.slot(SlotsId(0)), Some(&Value::str("old")));
    assert_eq!(s.derive(DerivesId(0)), Some(&Value::str("old")));
    assert_eq!(s.reader().epoch(), old.epoch());
    assert_eq!(s.reader().node_at(0), old.node_at(0));
    assert!(s.take_revision().is_none());
    s.action(ActionsId(0), &[]).unwrap();
    assert_eq!(s.reader().node_at(0).unwrap().text, "next");
    assert_eq!(old.node_at(0).unwrap().text, "old");
}

#[test]
fn region_work_skips_retained_rows_on_an_unrelated_write() {
    for size in [8, 64] {
        for (shape, per_row) in [
            ("text item.toString()", 1),
            ("view\n          view\n            text item.toString()", 3),
        ] {
            let source=format!("component App\n  state rows = range({size})\n  state spare = \"old\"\n  action unrelated\n    spare = \"new\"\n  action append\n    rows = rows.concat([{size}])\n  view\n    view\n      for item in rows key=item\n        {shape}\n");
            let p = compile(&source);
            for seed in [false, true] {
                let mut s = crate::boot(&p, 2, Default::default()).unwrap();
                let parent = s.reader().node_at(0).unwrap().id;
                let counts = |s: &Session<'_>| {
                    let c = s.core.collection(parent).unwrap();
                    (c.row_reads(), c.visits())
                };
                let (reads, visits) = counts(&s);
                let before = s.state.as_ref().unwrap().evaluations;
                let start = std::time::Instant::now();
                s.action_with(ActionsId(0), &[], |turn, _| {
                    if seed {
                        let collection = turn.collection(parent).unwrap();
                        for id in collection.iter() {
                            std::hint::black_box(collection.row(id));
                        }
                    }
                    Ok(())
                })
                .unwrap();
                let idle = start.elapsed();
                assert_eq!(s.state.as_ref().unwrap().evaluations, before);
                let (read, visit) = counts(&s);
                if cfg!(debug_assertions) {
                    assert_eq!((read - reads == 0 && visit - visits == 0), !seed);
                }
                let start = std::time::Instant::now();
                s.action(ActionsId(1), &[]).unwrap();
                let elapsed = start.elapsed();
                let (after, done) = counts(&s);
                assert_eq!(
                    s.state.as_ref().unwrap().evaluations - before,
                    (size as usize + 1) * per_row
                );
                println!("{size} rows of {per_row} nodes seed={seed}: unrelated reads/edits {}/{} in {idle:?}, append {}/{} in {elapsed:?}",read-reads,visit-visits,after-read,done-visit);
                if cfg!(debug_assertions) {
                    assert!(after - read <= size + 1);
                    assert_eq!(done - visit, 1);
                }
                let children = s.reader().child_order(parent);
                assert_eq!(children.len(), size as u32 + 1);
                let reader = s.reader();
                let mut last = children.get(size as u32).unwrap();
                for _ in 1..per_row {
                    last = reader.child_order(last).get(0).unwrap();
                }
                assert_eq!(reader.get(last).unwrap().text, size.to_string().as_str());
                let last = s.reader();
                let refused =
                    s.action_with(ActionsId(1), &[], |_, _| Err(CoreFault::BudgetExceeded));
                assert!(matches!(refused, Err(ActionError::Core(_))));
                assert_eq!(s.reader().epoch(), last.epoch());
                assert_eq!(s.reader().child_order(parent).len(), children.len());
            }
        }
    }
}

#[test]
fn a_computed_change_visits_one_derive_and_one_mounted_binding() {
    for n in [8, 64] {
        let mut source = String::from("component App\n");
        for i in 0..n {
            source.push_str(&format!(
                "  state s{i} = \"old\"\n  derive d{i} = s{i} + \"!\"\n"
            ));
        }
        source.push_str("  action change(v: string)\n    s0 = v\n  view\n    view\n");
        for i in 0..n {
            let handler = if i == 0 {
                " testId=\"edit\" input=change"
            } else {
                ""
            };
            source.push_str(&format!("      text d{i}{handler}\n"));
        }
        let p = compile(&source);
        for seed in [false, true] {
            let mut session = crate::boot(&p, 1, Default::default()).unwrap();
            if seed {
                let state = session.state.as_mut().unwrap();
                (0..n).for_each(|i| state.graph.readers[0].insert(i));
            }
            let target = session.target("edit").unwrap();
            let start = std::time::Instant::now();
            session
                .dispatch(target, EventKind::Input, Some(Value::str("new")))
                .unwrap();
            let evaluations = session.state.as_ref().unwrap().evaluations;
            println!(
                "{n} computed derives seed={seed}: {evaluations} bodies in {:?}",
                start.elapsed()
            );
            assert_eq!(evaluations, if seed { n + 1 } else { 2 });
            assert_eq!(session.reader().get(target).unwrap().text, "new!");
        }
    }
}

#[test]
fn nested_text_contributions_charge_rows_only_when_their_inputs_change() {
    for n in [8, 64] {
        let source = format!("component App\n  state rows = range({n})\n  state visible = true\n  state idle = false\n  action unrelated\n    idle = true\n  action hide\n    visible = false\n  view\n    view\n      for item in rows key=item\n        text item.toString()\n        if visible\n          text \"detail\"\n");
        let plan = compile(&source);
        for seed in [false, true] {
            let mut s = crate::boot(&plan, 1, Default::default()).unwrap();
            let parent = s.reader().node_at(0).unwrap().id;
            let reads = |s: &Session<'_>| s.core().collection(parent).unwrap().row_reads();
            let before = reads(&s);
            if seed {
                s.state
                    .as_mut()
                    .unwrap()
                    .region
                    .as_mut()
                    .unwrap()
                    .reads
                    .insert(2);
            }
            let start = std::time::Instant::now();
            s.action(ActionsId(0), &[]).unwrap();
            let idle = reads(&s) - before;
            let after = reads(&s);
            let elapsed = start.elapsed();
            let start = std::time::Instant::now();
            s.action(ActionsId(1), &[]).unwrap();
            let changed = reads(&s) - after;
            println!("{n} nested rows seed={seed}: unrelated {idle} in {elapsed:?}, hide {changed} in {:?}", start.elapsed());
            if cfg!(debug_assertions) {
                assert_eq!(idle, if seed { 2 * n } else { 0 });
                // Reconciliation reads the old list. Each removed row is
                // also validated and read when its key is removed.
                let old_rows = 2 * n;
                assert!(changed <= old_rows + 2 * n);
            }
            assert_eq!(s.reader().child_order(parent).len(), n as u32);
        }
    }
}

#[test]
fn property_publication_visits_only_the_changed_binding() {
    for size in [8, 64] {
        let mut source = "component App\n  state label = \"before\"\n  state quiet = \"held\"\n  action change(v: string)\n    label = v\n  view\n    view\n".to_owned();
        for i in 0..size {
            let read = if i == 0 { "label" } else { "quiet" };
            source.push_str(&format!(
                "      text \"row\" aria-label={read} testId=\"n{i}\"\n"
            ));
        }
        let plan = compile(&source);
        for seed in [false, true] {
            let mut session = crate::boot(&plan, 1, Default::default()).unwrap();
            let base = session.take_revision().unwrap();
            session.acknowledge(base.epoch).unwrap();
            let held = session.reader();
            let before = session.core().counters();
            let input = [Value::str("after")];
            let start = std::time::Instant::now();
            session
                .action_with(ActionsId(0), &input, |turn, state| {
                    // The seed restages every label at its correct value: the output is
                    // unchanged and only the visits show the excess work.
                    if seed {
                        for binding in &state.graph.bindings {
                            if let Destination::Property(
                                node,
                                Field::String(StringProperty::Label),
                            ) = binding.target
                            {
                                let value = if binding.reads.contains(&0) {
                                    "after"
                                } else {
                                    "held"
                                };
                                turn.set_string_property(node, StringProperty::Label, value)?;
                            }
                        }
                    }
                    Ok(())
                })
                .unwrap();
            let elapsed = start.elapsed();
            let visits =
                session.core().counters().settlement_row_visits - before.settlement_row_visits;
            let delta = session.take_revision().unwrap();
            let records = delta.delta.records().count();
            assert_eq!(records, 1, "the seed's output equals the change's");
            if cfg!(debug_assertions) {
                assert_eq!(visits == 1, !seed, "{visits} visits");
            }
            println!(
                "{size} properties, seed={seed}, visits={visits}, records={records}, {elapsed:?}"
            );
            assert_eq!(
                held.node_at(1)
                    .unwrap()
                    .properties
                    .string(StringProperty::Label)
                    .unwrap(),
                "before"
            );
            if !seed {
                let bytes = delta.delta.encode().unwrap();
                assert_ne!(bytes[0] & 0x80, 0);
                assert!(bytes.ends_with(b"after"));
                session.acknowledge(delta.epoch).unwrap();
                let reader = session.reader();
                let reject = session.action_with(ActionsId(0), &[Value::str("bad")], |_, _| {
                    Err(CoreFault::InvalidPhase)
                });
                assert!(reject.is_err());
                assert_eq!(session.reader().epoch(), reader.epoch());
                assert_eq!(session.reader().node_at(1), reader.node_at(1));
                assert!(session.take_revision().is_none());
            }
        }
    }
}

struct Counting;
thread_local! {
    static ALLOCATIONS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
fn counted(layout: std::alloc::Layout) -> std::alloc::Layout {
    let _ = ALLOCATIONS.try_with(|c| c.set(c.get().map(|n| n + 1)));
    layout
}
// SAFETY: every call forwards to the system allocator unchanged.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        std::alloc::System.alloc(counted(layout))
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        std::alloc::System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        std::alloc::System.realloc(ptr, counted(layout), size)
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

fn allocations(f: impl FnOnce()) -> usize {
    ALLOCATIONS.with(|c| c.set(Some(0)));
    f();
    ALLOCATIONS.with(|c| c.replace(None)).unwrap()
}

/// Installing a committed turn moves prepared records and allocates nothing;
/// the seed inserts a subscription after the commit, as the earlier install did.
#[test]
fn install_after_commit_allocates_nothing() {
    let plan = compile("component App\n  state pick = true\n  state a = \"left\"\n  state b = \"right\"\n  action right\n    pick = false\n  view\n    text pick ? a : b\n");
    let mut s = crate::boot(&plan, 1, Default::default()).unwrap();
    for seed in [false, true] {
        let state = s.state.as_mut().unwrap();
        let mut candidate = Candidate::default();
        candidate.changes.insert(0, Value::Bool(false));
        candidate.subscribe(&state.graph, 0, BTreeSet::from([0, 2]));
        let prepared = Prepared {
            candidate,
            runs: 1,
            region_reads: None,
            names: s.mounted.names.clone(),
            lines: vec!["router push refused: seeded".into()],
        };
        s.journal.reserve(1);
        let journal = &mut s.journal;
        let n = allocations(|| {
            install(state, &mut s.mounted, journal, prepared);
            if seed {
                state.graph.readers[3].insert(7);
            }
        });
        assert_eq!(n == 0, !seed, "{n} allocations");
    }
}

/// After each guard switch the binding reads exactly the taken branch, and
/// a write to the other branch runs nothing; the seed keeps the old
/// subscription, so the stale read runs the binding again.
#[test]
fn a_guard_switch_moves_the_read_set_and_its_subscription() {
    let p = compile("component App\n  state pick = true\n  state a = \"left\"\n  state b = \"right\"\n  action right\n    pick = false\n  action editLeft\n    a = \"new left\"\n  action editRight\n    b = \"new right\"\n  view\n    text (pick ? a : b)\n");
    for seed in [false, true] {
        let mut s = crate::boot(&p, 1, Default::default()).unwrap();
        let reads = |s: &Session<'_>| {
            let state = s.state.as_ref().unwrap();
            let readers: Vec<_> = (0..3).map(|i| state.graph.readers[i].contains(0)).collect();
            let read: Vec<_> = state.graph.bindings[0].reads.iter().copied().collect();
            (read, readers, state.evaluations)
        };
        assert_eq!(reads(&s).0, [0, 1]);
        assert_eq!(reads(&s).1, [true, true, false]);
        s.action(ActionsId(0), &[]).unwrap();
        if seed {
            s.state.as_mut().unwrap().graph.readers[1].insert(0);
        } else {
            assert_eq!(reads(&s).0, [0, 2]);
            assert_eq!(reads(&s).1, [true, false, true]);
        }
        s.action(ActionsId(1), &[]).unwrap();
        if cfg!(debug_assertions) {
            assert_eq!(
                reads(&s).2 == 1,
                !seed,
                "a write to the untaken branch runs nothing"
            );
        }
        s.action(ActionsId(2), &[]).unwrap();
        assert_eq!(s.reader().node_at(0).unwrap().text, "new right");
    }
}

impl Session<'_> {
    fn action_with(
        &mut self,
        id: ActionsId,
        params: &[Value],
        before_settlement: impl FnOnce(&mut Turn<'_>, &State) -> Result<(), CoreFault>,
    ) -> Result<(), ActionError> {
        self.invoke(id, params, Context::default(), before_settlement)
            .map(drop)
    }
}
