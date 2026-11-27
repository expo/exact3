use super::*;
use crate::admit;

/// Binding executions and region rows evaluated; counted in development only.
fn runs(s: &Session<'_>) -> Option<usize> {
    #[cfg(debug_assertions)]
    return Some(s.state.as_ref().unwrap().runs);
    #[cfg(not(debug_assertions))]
    return s.state.as_ref().and(None);
}

fn compile(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

#[test]
fn slot_write_updates_the_scene_and_its_reader_only() {
    for size in [8, 64] {
        let mut source = String::from("component App\n");
        for i in 0..size {
            source.push_str(&format!("  state s{i} = \"old\"\n  derive d{i} = s{i}\n"));
        }
        source.push_str("  action change\n    s0 = \"new\"\n  view\n    view\n");
        for i in 0..size {
            source.push_str(&format!("      text d{i}\n"));
        }
        for seed in [false, true] {
            let plan = compile(&source);
            let missing = admit(&plan).unwrap().missing;
            assert!(missing.is_empty(), "{missing:?}");
            let mut s = crate::boot(&plan, 1, Default::default()).unwrap();
            let old = s.reader();
            let before = s.core().demand_counters();
            let before_runs = runs(&s);
            let start = std::time::Instant::now();
            s.action_with(ActionsId(0), &[], |turn, state| {
                if seed {
                    for cell in state.derives.iter().filter_map(Derived::cell) {
                        turn.retain(cell, RootKind::Settlement)?;
                        turn.release(cell, RootKind::Settlement)?;
                    }
                }
                Ok(())
            })
            .unwrap();
            let elapsed = start.elapsed();
            let after = s.core().demand_counters();
            let bodies = after.bodies_executed - before.bodies_executed;
            let marks = after.frontier_marks - before.frontier_marks;
            let ran = runs(&s).zip(before_runs).map(|(a, b)| a - b);
            println!(
                "{size} slots, seed={seed}, {bodies} bodies, {marks} frontier marks, {ran:?} binding runs, {elapsed:?}"
            );
            // One derive body, one frontier mark and one binding execution;
            // the seed retains every derive and marks all of them.
            if cfg!(debug_assertions) {
                assert_eq!((bodies, ran), (1, Some(1)));
                assert_eq!(marks, if seed { size as u64 } else { 1 });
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
        let source=format!("component App\n  state rows = range({size})\n  state spare = \"old\"\n  action unrelated\n    spare = \"new\"\n  action append\n    rows = rows.concat([{size}])\n  view\n    view\n      for item in rows key=item\n        text item.toString()\n");
        let p = compile(&source);
        for seed in [false, true] {
            let mut s = crate::boot(&p, 2, Default::default()).unwrap();
            let parent = s.reader().node_at(0).unwrap().id;
            let counts = |s: &Session<'_>| {
                let c = s.core.collection(parent).unwrap();
                (c.row_reads(), c.visits())
            };
            let (reads, visits) = counts(&s);
            let before = runs(&s);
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
            let (read, visit) = counts(&s);
            if cfg!(debug_assertions) {
                assert_eq!((read - reads == 0 && visit - visits == 0), !seed);
            }
            assert_eq!(runs(&s), before);
            let start = std::time::Instant::now();
            s.action(ActionsId(1), &[]).unwrap();
            let elapsed = start.elapsed();
            let (after, done) = counts(&s);
            // A list change evaluates every row's key and text again.
            let ran = runs(&s).zip(before).map(|(a, b)| a - b);
            assert!(ran.is_none_or(|n| n == size as usize + 1), "{ran:?}");
            println!("{size} rows seed={seed}: unrelated reads/edits {}/{} in {idle:?}, append {}/{} in {elapsed:?}",read-reads,visit-visits,after-read,done-visit);
            if cfg!(debug_assertions) {
                assert!(after - read <= size + 1);
                assert_eq!(done - visit, 1);
            }
            let children = s.reader().child_order(parent);
            assert_eq!(children.len(), size as u32 + 1);
            assert_eq!(
                s.reader()
                    .get(children.get(size as u32).unwrap())
                    .unwrap()
                    .text,
                size.to_string().as_str()
            );
            let last = s.reader();
            let refused = s.action_with(ActionsId(1), &[], |_, _| Err(CoreFault::BudgetExceeded));
            assert!(matches!(refused, Err(ActionError::Core(_))));
            assert_eq!(s.reader().epoch(), last.epoch());
            assert_eq!(s.reader().child_order(parent).len(), children.len());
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
        let mut readers = BTreeMap::new();
        readers.insert(2, BTreeSet::from([0]));
        let prepared = Prepared {
            runs: 1,
            changes: BTreeMap::from([(SlotsId(0), (1, Value::Bool(false)))]),
            dependencies: vec![(0, BTreeSet::from([SlotsId(0), SlotsId(2)]), true)],
            region_reads: None,
            readers,
            lines: vec!["router push refused: seeded".into()],
        };
        s.journal.reserve(1);
        let journal = &mut s.journal;
        let n = allocations(|| {
            install(state, journal, prepared);
            if seed {
                state.readers[3].insert(7);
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
            let readers: Vec<_> = (0..3).map(|i| state.readers[i].contains(&0)).collect();
            let read: Vec<_> = state.bindings[0].reads.iter().map(|id| id.0).collect();
            (read, readers, runs(s).unwrap_or(usize::from(seed)))
        };
        assert_eq!(reads(&s).0, [0, 1]);
        assert_eq!(reads(&s).1, [true, true, false]);
        s.action(ActionsId(0), &[]).unwrap();
        if seed {
            s.state.as_mut().unwrap().readers[1].insert(0);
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
