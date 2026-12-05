//! Count work in the mounted collection and its layout driver at three logical lengths.
use super::*;
use exact_plan::ActionsId;

const DOC: &str = r#"component App
  state values: number[] = []
  state taller = false
  action replace(rows: number[])
    values = rows
  action changeHeight
    taller = not taller
  view
    list appearance="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
      for i in values key=i
        view height=(taller ? 25 : 24)
"#;

fn numbers(range: std::ops::Range<i32>) -> Value {
    Value::list(range.map(|n| Value::Number(f64::from(n))).collect())
}

fn settle(s: &mut Session, id: SlotId, mut at: f64) -> [u64; 4] {
    let mut work = [0; 4];
    for _ in 0..10 {
        let f = s.report_window(id, at).unwrap();
        let c = s.core().layout_counters();
        for (sum, n) in work.iter_mut().zip([
            c.nodes_measured,
            c.containers_laid_out,
            c.child_visits,
            c.solver_work,
        ]) {
            *sum += n;
        }
        if f.measured && f.offset == at {
            return work;
        }
        at = f.offset;
    }
    panic!("fixed rows did not settle");
}

fn rows(s: &Session, id: SlotId) -> BTreeSet<SlotId> {
    let l = s.list(id).unwrap();
    l.mounted
        .iter()
        .filter_map(|m| matches!(m.child, Child::Row(_)).then_some(m.slot.unwrap()))
        .collect()
}

#[test]
fn window_work_at_three_logical_lengths() {
    let p = Plan::decode(&contract::compile(DOC).unwrap().encode()).unwrap();
    for n in [100, 10_000, 1_000_000] {
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..n)]).unwrap();
        let bootstrap = rows(&s, id).len();
        let middle = f64::from(n / 2 * 24);
        settle(&mut s, id, middle);
        let before = rows(&s, id);
        let keys = s.core().table_work().read().keys_compared;
        let render = s.core().table_work().read().rows_rendered;
        let work = settle(&mut s, id, middle + 24.);
        let after = rows(&s, id);
        let rendered = s.core().table_work().read().rows_rendered - render;
        let scroll_keys = s.core().table_work().read().keys_compared - keys;
        if cfg!(debug_assertions) {
            assert_eq!(scroll_keys, 3);
            assert_eq!(rendered, 1);
        }
        let mounted = after.difference(&before).count();
        let retired = before.difference(&after).count();
        eprintln!("{n}: bootstrap={bootstrap} window={} row-scroll compared-keys={scroll_keys} mount={mounted} retire={retired} render={rendered} [revalidated,roots,visits,solver]={work:?}", after.len());
        assert!(
            work[0] <= 1 && work[1] == 0 && work[2] <= 15 && work[3] <= 122,
            "{work:?}"
        );
        assert_eq!((bootstrap, before.len(), mounted, retired), (16, 12, 1, 1));
        for (start, end, delta) in [(-1, n, 24.), (0, n + 1_000, 0.)] {
            assert_eq!(s.list(id).unwrap().len(), n as usize);
            let keys = s.core().table_work().read().keys_compared;
            let at = s.window_position(id).unwrap();
            let render = s.core().table_work().read().rows_rendered;
            s.action(ActionsId(0), &[numbers(start..end)]).unwrap();
            let (offset, maximum) = s.window_position(id).unwrap();
            let count = s.core().layout_counters();
            let logical_keys = s.core().table_work().read().keys_compared - keys;
            if cfg!(debug_assertions) {
                assert_eq!(logical_keys, (end - start - n) as u64);
            }
            let mounted = rows(&s, id);
            let rendered = s.core().table_work().read().rows_rendered - render;
            eprintln!(
                "{n}: replace {start}..{end} logical-keys={logical_keys} mount={} retire={} render={rendered} layouts={} measures={} anchor={} extent={} solver={} questions={}",
                mounted.difference(&after).count(),
                after.difference(&mounted).count(),
                count.containers_laid_out,
                count.nodes_measured,
                offset - at.0,
                maximum - at.1,
                count.solver_work,
                count.solver_questions,
            );
            assert!(
                count.nodes_measured <= 1
                    && count.containers_laid_out == 0
                    && count.child_visits <= 14
                    && count.solver_work <= 91,
                "{count:?}"
            );
            assert_eq!(mounted, after);
            assert_eq!(rendered, 0);
            assert_eq!(
                (offset - at.0, maximum - at.1),
                (delta, if delta == 0. { 24_000. } else { 24. })
            );
            if start == -1 {
                s.action(ActionsId(0), &[numbers(0..n)]).unwrap();
                assert_eq!(s.window_position(id), Some(at));
                assert_eq!(rows(&s, id), after);
            }
        }
        let edge = s.window_position(id).unwrap().1;
        settle(&mut s, id, edge);
        let last = (n + 999) as f64;
        let l = s.list(id).unwrap();
        assert!(l
            .mounted
            .iter()
            .any(|m| matches!(m.child, Child::Row(i) if l.row(i).item.as_number() == Some(last))));
        assert!(rows(&s, id).len() <= 12);
    }
}

#[test]
fn the_bounds_reject_an_eager_mount_and_a_whole_window_relayout() {
    // Removing the option still renders exactly the same item bodies.
    let fixture = DOC.replace(
        "height=(taller ? 25 : 24)",
        "height=24 min-height=(taller ? 1 : 0)",
    );
    for eager in [false, true] {
        let source = if eager {
            fixture.replace("virtualized=true estimated-item-height=24 ", "")
        } else {
            fixture.clone()
        };
        let p = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..100)]).unwrap();
        let reader = s.reader();
        let live = (0..).take_while(|i| reader.node_at(*i).is_some()).count();
        assert_eq!(live <= 35, !eager, "{live} mounted nodes");
        if eager {
            continue;
        }
        let mut clean_entries = Vec::new();
        for dirty in [false, true] {
            settle(&mut s, id, 1200.);
            for (step, offset) in [1224., 1248., 1272., 1248.].into_iter().enumerate() {
                let entries = crate::lists::index::work::entries();
                let rendered = s.core().table_work().read().rows_rendered;
                // Both minima leave the 24 px box unchanged. This input nevertheless
                // invalidates every mounted row on each scroll.
                let extra = if dirty {
                    let before: Vec<_> = rows(&s, id)
                        .into_iter()
                        .map(|slot| (slot, s.reader().get(slot).unwrap().frame()))
                        .collect();
                    s.action(ActionsId(1), &[]).unwrap();
                    for (slot, frame) in before {
                        assert_eq!(frame, s.reader().get(slot).unwrap().frame());
                    }
                    s.core().layout_counters().nodes_measured
                } else {
                    0
                };
                let work = settle(&mut s, id, offset);
                let render = s.core().table_work().read().rows_rendered - rendered;
                eprintln!("dirty={dirty} render={render} work={work:?} extra={extra}");
                if cfg!(debug_assertions) {
                    assert_eq!(render <= 1 && work[0] + extra <= 1, !dirty);
                }
                let visited = crate::lists::index::work::entries() - entries;
                if dirty {
                    assert!(
                        visited > clean_entries[step],
                        "the seeded turn must visit extra index entries"
                    );
                } else {
                    clean_entries.push(visited);
                }
            }
        }
    }
}

#[test]
fn refused_feedback_restores_the_anchor_extents_and_mounted_generations() {
    let p = Plan::decode(&contract::compile(DOC).unwrap().encode()).unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
    let id = s.target("list").unwrap();
    s.action(ActionsId(0), &[numbers(0..100)]).unwrap();
    settle(&mut s, id, 120.);
    let before = (
        s.window_position(id),
        rows(&s, id),
        s.list_generations().unwrap().clone(),
    );
    s.limits().outcome_records = s.core().outcomes().len();
    assert!(s.report_window(id, 480.).is_err());
    assert_eq!(
        before,
        (
            s.window_position(id),
            rows(&s, id),
            s.list_generations().unwrap().clone()
        )
    );
    s.limits().outcome_records = usize::MAX;
    settle(&mut s, id, 480.);
    assert_eq!(s.window_position(id).unwrap().0, 480.);
    assert_ne!(before.1, rows(&s, id));
}

/// Measured inside the action or report, including settlement and allocation, with
/// the caller's already constructed input outside the bracket.
fn sample(s: &mut Session, turn: impl FnOnce(&mut Session) -> u64) -> [u64; 5] {
    let before = s.core().table_work().read();
    let entries = crate::lists::index::work::entries();
    let mut nodes = 0;
    let (_, bytes) = super::super::work_tests::allocation_work(|| nodes = turn(s));
    let after = s.core().table_work().read();
    [
        nodes,
        after.rows_rendered - before.rows_rendered,
        after.keys_compared - before.keys_compared,
        crate::lists::index::work::entries() - entries,
        bytes as u64,
    ]
}

#[test]
fn drawn_turn_work_counts_index_entries_and_allocated_bytes() {
    let mut failures = Vec::new();
    for n in [100, 10_000, 1_000_000] {
        let source = DOC
            .replace("  action replace", "  state single = \"a\"\n  state edges = 0\n  action replace")
            .replace("  view\n", "  action changeOne\n    single = single == \"a\" ? \"b\" : \"a\"\n  action reached\n    edges = edges + 1\n  action append(value: number)\n    values = values.concat([value])\n  action prepend(value: number)\n    values = [value].concat(values)\n  view\n")
            .replace("testId=\"list\"", "reach-margin=\"0px\" reachend=reached testId=\"list\"")
            .replace("view height=(taller", &format!("text (i == {} ? single : \"row\") height=(taller", n/2));
        let plan = contract::compile(&source).unwrap();
        let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..n)]).unwrap();
        let at = f64::from(n / 2 * 24);
        settle(&mut s, id, at);
        let mut check = |kind: &str, work: [u64; 5], bound: [u64; 5]| {
            eprintln!("work {n} {kind} {work:?}");
            if work.iter().zip(bound).any(|(&v, max)| v > max) {
                failures.push(format!("{n} {kind}: {work:?} exceeds {bound:?}"));
            }
        };
        check(
            "scroll",
            sample(&mut s, |s| settle(s, id, at + 24.)[0]),
            [1, 1, 3, 8192, 524288],
        );
        check(
            "one-cell",
            sample(&mut s, |s| {
                s.action(ActionsId(2), &[]).unwrap();
                s.core().layout_counters().nodes_measured
            }),
            [4, 1, 8, 512, 32768],
        );
        check(
            "all-cell",
            sample(&mut s, |s| {
                s.action(ActionsId(1), &[]).unwrap();
                s.core().layout_counters().nodes_measured
            }),
            [32, 12, 36, 512, 196608],
        );
        check(
            "measurement",
            sample(&mut s, |s| settle(s, id, at)[0]),
            [32, 12, 36, 8192, 524288],
        );
        for (kind, action, argument, size) in [
            ("append", 4, Value::Number(f64::from(n)), n as u64 + 1),
            ("prepend", 5, Value::Number(-1.), n as u64 + 2),
            ("replace", 0, numbers(n..2 * n), n as u64),
        ] {
            let mut work = sample(&mut s, |s| {
                let result = s.action(ActionsId(action), &[argument]);
                if action != 0 && n == 1_000_000 {
                    assert!(matches!(
                        result,
                        Err(ActionError::Trap(Trap::IterationLimit { .. }))
                    ));
                    return 0;
                }
                result.unwrap();
                s.core().layout_counters().nodes_measured
            });
            // Concat returns a complete replacement value. Charge its evaluation
            // and all supplied keys, including the unchanged prefix or suffix.
            if action != 0 && n == 1_000_000 {
                check(&format!("{kind}-concat-refused"), work, [0, 0, 0, 0, 16384]);
                // At this length the same one-row membership edit can still arrive
                // as a complete value supplied to an action. Keep its accepted cost.
                let first = if action == 4 { 0 } else { -1 };
                let supplied = numbers(first..n + 1);
                let before = rows(&s, id);
                work = sample(&mut s, |s| {
                    s.action(ActionsId(0), &[supplied]).unwrap();
                    s.core().layout_counters().nodes_measured
                });
                assert_eq!(rows(&s, id), before);
            }
            assert_eq!(s.list(id).unwrap().len() as u64, size);
            let bound = if action == 0 {
                [48, 24, size + 100, 64 * size + 8192, 1024 * size + 524288]
            } else if n == 1_000_000 {
                // One-row supplied append/prepend allocates and indexes only the changed
                // and mounted rows, not the million-row membership.
                [1, 0, 1, 1024, 98304]
            } else {
                // Concat at n <= 10,000 builds a fresh list value inside evaluation, then
                // applies only the single end-key edit to the index.
                [1, 0, 1, 1024, 1024 * size + 524288]
            };
            check(kind, work, bound);
        }
        let end = s.window_position(id).unwrap().1;
        check(
            "end",
            sample(&mut s, |s| {
                let frame = s.report_window(id, end).unwrap();
                assert!(frame.reached);
                let mut nodes = s.core().layout_counters().nodes_measured;
                s.dispatch(id, EventKind::Reachend, None).unwrap();
                nodes += s.core().layout_counters().nodes_measured;
                nodes + settle(s, id, end)[0]
            }),
            [48, 24, 180, 16384, 1048576],
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A report that measures zero-height rows changes the set of their keys in place, so its
/// work is the window's and not the set's. A windowed row's height varies only with state,
/// so the rows are 1,000,000 of 0 px: each report at the start measures a window of rows
/// not measured before. After 2,048 reports have measured some 16,000 of them, one more
/// stays within an allowance of the window's size.
#[test]
fn a_report_past_measured_zero_rows_does_work_in_proportion_to_the_window() {
    let source = DOC
        .replace("state taller = false", "state taller = true")
        .replace("height=(taller ? 25 : 24)", "height=(taller ? 0 : 24)");
    let plan = contract::compile(&source).unwrap();
    let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
    let id = s.target("list").unwrap();
    s.action(ActionsId(0), &[numbers(0..1_000_000)]).unwrap();
    for _ in 0..2048 {
        s.report_window(id, 0.).unwrap();
    }
    let zeroes = s.list(id).unwrap().zeroes.borrow().keys.len();
    let work = sample(&mut s, |s| {
        s.report_window(id, 0.).unwrap();
        s.core().layout_counters().nodes_measured
    });
    eprintln!("zero report after {zeroes} zero rows: {work:?}");
    assert!(zeroes > 16_000, "{zeroes}");
    let bound = [32, 16, 48, 8192, 524288];
    assert!(
        work.iter().zip(bound).all(|(v, max)| *v <= max),
        "{work:?} exceeds {bound:?}"
    );
    // A refused report that measured new zero rows leaves the set as it was.
    let held = |s: &Session| s.list(id).unwrap().zeroes.borrow().keys.clone();
    let before = held(&s);
    s.limits().outcome_records = s.core().outcomes().len();
    assert!(s.report_window(id, 0.).is_err());
    assert_eq!(held(&s), before);
    s.limits().outcome_records = usize::MAX;
    s.report_window(id, 0.).unwrap();
    assert!(held(&s).len() > before.len());
}

#[test]
fn a_refused_body_or_membership_change_restores_the_shared_index() {
    let plan = contract::compile(DOC).unwrap();
    for replace in [false, true] {
        let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..100)]).unwrap();
        settle(&mut s, id, 1200.);
        let geometry = s.list(id).unwrap().index.clone();
        let before = (
            geometry.borrow().fingerprint(),
            rows(&s, id),
            s.window_position(id),
        );
        let action = if replace { ActionsId(0) } else { ActionsId(1) };
        let params: Vec<_> = replace.then(|| numbers(-1..100)).into_iter().collect();
        s.limits().outcome_records = s.core().outcomes().len();
        assert!(s.action(action, &params).is_err());
        assert_eq!(
            before,
            (
                geometry.borrow().fingerprint(),
                rows(&s, id),
                s.window_position(id)
            )
        );
        s.limits().outcome_records = usize::MAX;
        s.action(action, &params).unwrap();
        assert!(Rc::ptr_eq(&geometry, &s.list(id).unwrap().index));
        assert_ne!(before.0, geometry.borrow().fingerprint());
    }
}

#[test]
fn keyed_membership_edits_and_a_width_change_bound_work_at_each_length() {
    let source = DOC
        .replace("width=120", "width=(taller ? 80 : 120)")
        .replace("height=(taller ? 25 : 24)", "height=24");
    let plan = contract::compile(&source).unwrap();
    for n in [100usize, 10_000, 1_000_000] {
        let mut session = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = session.target("list").unwrap();
        let mid = n / 2;
        let offset = (mid * 24) as f64 + 3.0;
        for kind in [
            "reverse",
            "move",
            "filter-half",
            "remove",
            "insert",
            "width",
        ] {
            session
                .action(ActionsId(0), &[numbers(0..n as i32)])
                .unwrap();
            settle(&mut session, id, offset);
            let mut keys: Vec<_> = (0..n).collect();
            // Removing the first visible key chooses its first surviving successor.
            let anchor = match kind {
                "reverse" => {
                    keys.reverse();
                    mid
                }
                "move" => {
                    let key = keys.remove(mid);
                    keys.insert(1, key);
                    mid
                }
                "filter-half" => {
                    keys.retain(|k| k % 2 != 0);
                    mid + 1
                }
                "remove" => {
                    keys.remove(mid);
                    mid + 1
                }
                "insert" => {
                    keys.insert(mid, n);
                    mid
                }
                "width" => mid,
                _ => unreachable!(),
            };
            let pos = keys.iter().position(|k| *k == anchor).unwrap();
            let size = keys.len();
            let argument = Value::list(keys.into_iter().map(|k| Value::Number(k as f64)).collect());
            let work = sample(&mut session, |s| {
                if kind == "width" {
                    s.action(ActionsId(1), &[]).unwrap();
                } else {
                    s.action(ActionsId(0), &[argument]).unwrap();
                }
                let nodes = s.core().layout_counters().nodes_measured;
                let at = s.window_position(id).unwrap().0;
                nodes + settle(s, id, at)[0]
            });
            let list = session.list(id).unwrap();
            assert_eq!(list.len(), size);
            let at = session.window_position(id).unwrap().0;
            eprintln!("work {n} {kind} {work:?}, anchor {anchor} at {pos}, offset {at}");
            assert_eq!(at, (pos * 24) as f64 + 3.);
            if kind == "width" {
                assert_eq!(list.port.unwrap().1, 80.);
            }
            let linear = if kind == "width" { 0 } else { n as u64 };
            let bounds = [
                96,
                32,
                linear + 256,
                64 * linear + 16384,
                1024 * linear + 1048576,
            ];
            assert!(
                work.iter().zip(bounds).all(|(&cost, limit)| cost <= limit),
                "{n} {kind}: {work:?} exceeds {bounds:?}"
            );
        }
    }
}

/// A replacement that keeps the keys and their order runs the changed item's key alone,
/// reads each kept row once and changes the membership in place when the turn commits: a
/// mounted row shows its new item, a row outside the window renders nothing, and a
/// refused turn leaves the membership it had.
#[test]
fn a_replacement_in_the_kept_order_changes_its_rows_in_place() {
    let source = r#"shape Row
  id: number
  title: string
component App
  state values: Row[] = []
  action replace(rows: Row[])
    values = rows
  view
    list appearance="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
      for item in values key=item.id
        text item.title height=24 testId=`row-${item.id}`
"#;
    let plan = contract::compile(source).unwrap();
    let row =
        |id: usize, title: &str| Value::record(vec![Value::Number(id as f64), Value::str(title)]);
    let shown = |s: &Session, name: &str| {
        let node = s.reader().get(s.target(name).unwrap()).unwrap();
        node.text.try_string().unwrap()
    };
    let same = exact_core_eval::equivalent;
    for n in [100usize, 10_000] {
        let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        let mut rows: Vec<Value> = (0..n).map(|i| row(i, "row")).collect();
        s.action(ActionsId(0), &[Value::list(rows.clone())])
            .unwrap();
        settle(&mut s, id, 0.);
        for (at, mounted) in [(1, true), (n - 1, false)] {
            let held = Rc::as_ptr(&s.list(id).unwrap().items);
            rows[at] = row(at, "changed");
            let before = s.core().table_work().read();
            s.action(ActionsId(0), &[Value::list(rows.clone())])
                .unwrap();
            let after = s.core().table_work().read();
            let l = s.list(id).unwrap();
            assert!(l.fresh.is_empty(), "the staged rows are folded in");
            assert_eq!(Rc::as_ptr(&l.items), held, "{n}: the membership is copied");
            assert!(same(&l.items[at].item, &rows[at]));
            if cfg!(debug_assertions) {
                let work = [
                    after.rows_visited - before.rows_visited,
                    after.rows_rendered - before.rows_rendered,
                ];
                assert_eq!(work, [n as u64, u64::from(mounted)], "{n} at {at}");
                assert!(after.keys_compared - before.keys_compared <= 8);
            }
            assert_eq!(s.target(&format!("row-{at}")).is_some(), mounted);
            if mounted {
                assert_eq!(shown(&s, &format!("row-{at}")), "changed");
            }
        }
        // A turn refused after its rows are staged leaves the membership it had, and no
        // later commit takes the staged row in: the refusal comes after the patch is
        // prepared, the row is then scrolled out of the window and back, which mounts it
        // again from the membership, and it shows the title it had. Seed: a core that folds
        // the refused stage into the membership shows the refused title there.
        for seed in [false, true] {
            let old = rows[2].clone();
            rows[2] = row(2, "refused");
            let rendered = s.core().table_work().read().rows_rendered;
            let mut staged = None;
            let refused = s.action_with(ActionsId(0), &[Value::list(rows.clone())], |t, state| {
                // The turn has rendered the row again; the membership that stands is as
                // it was.
                let stood = state.region.as_ref().unwrap().rows.as_ref().unwrap();
                let stood: &List = stood.1.downcast_ref().unwrap();
                let rendered = t.table_work().read().rows_rendered - rendered;
                staged = Some((rendered, same(&stood.items[2].item, &old)));
                Err(CoreFault::BudgetExceeded)
            });
            assert!(refused.is_err());
            let rendered = u64::from(cfg!(debug_assertions));
            assert_eq!(staged, Some((rendered, true)), "refused once staged");
            let l = s.list(id).unwrap();
            assert!(l.fresh.is_empty() && same(&l.items[2].item, &old));
            assert_eq!(shown(&s, "row-2"), "row");
            if seed {
                let region = s.state.as_mut().unwrap().region.as_mut().unwrap();
                let l = list_mut(region.rows.as_mut().unwrap().1.as_mut());
                Rc::make_mut(&mut l.items)[2].item = rows[2].clone();
            }
            settle(&mut s, id, 24. * (n as f64 - 4.));
            assert!(s.target("row-2").is_none(), "{n}: row 2 left the window");
            settle(&mut s, id, 0.);
            assert_eq!(shown(&s, "row-2") == "row", !seed, "{n}: seed={seed}");
            let l = s.list(id).unwrap();
            assert_eq!(same(&l.items[2].item, &old), !seed, "{n}: seed={seed}");
            if seed {
                let region = s.state.as_mut().unwrap().region.as_mut().unwrap();
                let l = list_mut(region.rows.as_mut().unwrap().1.as_mut());
                Rc::make_mut(&mut l.items)[2].item = old.clone();
            }
            rows[2] = old;
        }
        // The same replacement, accepted, is shown.
        rows[2] = row(2, "accepted");
        s.action(ActionsId(0), &[Value::list(rows.clone())])
            .unwrap();
        assert!(same(&s.list(id).unwrap().items[2].item, &rows[2]));
        assert_eq!(shown(&s, "row-2"), "accepted");
    }
}
