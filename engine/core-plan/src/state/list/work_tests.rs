//! Count work in the mounted collection and its layout driver at three logical lengths.
use super::*;
use exact_plan::ActionsId;

const DOC: &str = r#"component App:
  state values: number[] = []
  state taller = false
  action replace(rows: number[]):
    values = rows
  action changeHeight:
    taller = !taller
  view:
    list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list":
      for i in values key=i:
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
        assert_eq!(s.style_reader().list_total_count(id), Some(n as u32));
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
            assert_eq!(scroll_keys, 2);
            assert_eq!(rendered, 1);
        }
        let mounted = after.difference(&before).count();
        let retired = before.difference(&after).count();
        eprintln!(
            "{n}: bootstrap={bootstrap} window={} row-scroll compared-keys={scroll_keys} mount={mounted} retire={retired} render={rendered} [revalidated,roots,visits,solver]={work:?}",
            after.len()
        );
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
        s.list(id).unwrap().mounts.live.clone(),
    );
    s.limits().outcome_records = s.core().outcomes().len();
    assert!(s.report_window(id, 480.).is_err());
    assert_eq!(
        before,
        (
            s.window_position(id),
            rows(&s, id),
            s.list(id).unwrap().mounts.live.clone()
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
            .replace("  view:\n", "  action changeOne:\n    single = single == \"a\" ? \"b\" : \"a\"\n  action reached:\n    edges = edges + 1\n  action append(value: number):\n    values = values.concat([value])\n  action prepend(value: number):\n    values = [value].concat(values)\n  view:\n")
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
fn moving_the_first_row_does_not_allocate_for_every_row_it_passes() {
    let plan = contract::compile(DOC).unwrap();
    let cost = |distance| {
        let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        s.action(ActionsId(0), &[numbers(0..10_000)]).unwrap();
        let mut rows: Vec<_> = (0..10_000).map(|i| Value::Number(f64::from(i))).collect();
        rows[..distance].rotate_left(1);
        let next = Value::list(rows);
        sample(&mut s, |s| {
            s.action(ActionsId(0), &[next]).unwrap();
            0
        })[4]
    };
    let short = cost(2_000);
    let long = cost(10_000);
    assert!(long <= short + 65_536, "{short} vs {long}");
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
            let anchor = mid + usize::from(matches!(kind, "filter-half" | "remove"));
            match kind {
                "reverse" => keys.reverse(),
                "move" => keys[1..=mid].rotate_right(1),
                "filter-half" => keys.retain(|k| k % 2 != 0),
                "remove" => {
                    keys.remove(mid);
                }
                "insert" => keys.insert(mid, n),
                "width" => {}
                _ => unreachable!(),
            }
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
            let old_screen_displacement = (anchor - mid) * 24;
            assert_eq!(at, (pos * 24 - old_screen_displacement) as f64 + 3.);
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
    let source = r#"type Row = {
  id: number,
  title: string,
}
component App:
  state values: Row[] = []
  action replace(rows: Row[]):
    values = rows
  view:
    list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list":
      for item in values key=item.id:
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

fn arm_windows(n: usize) -> Plan {
    contract::compile(&format!(
        r#"component App
  state shown = true
  state divisor = 1
  action toggle
    shown = !shown
  action fail
    shown = false
    divisor = 0
  view
    column
      for group in [1, 2] key=group
        if shown || group == 2
          list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`window-${{group}}`
            for i in range({n}) key=(group == 2 ? i / divisor : i)
              Row(group=group, i=i)

component Row
  props
    group: number
    i: number
  state tall = false
  action grow
    tall = !tall
  view
    column testId=`row-${{group}}-${{i}}`
      button aria-label="Grow" height=12 press=grow testId=`grow-${{group}}-${{i}}`
      if tall
        view height=36 testId=`tall-${{group}}-${{i}}`
      else
        view height=12
"#
    )).unwrap()
}

fn drain(session: &mut Session) {
    while let Some(revision) = session.take_revision() {
        session.acknowledge(revision.epoch).unwrap();
    }
}

#[test]
fn the_refused_and_aborted_arm_exchange_keeps_both_windows_and_their_slots() {
    for n in [64, 512] {
        check_arm_exchange(n);
    }
}

fn check_arm_exchange(n: usize) {
    let p = arm_windows(n);
    let open = || {
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
        drain(&mut s);
        let a = s.target("window-1").unwrap();
        let b = s.target("window-2").unwrap();
        settle(&mut s, a, 432.);
        settle(&mut s, b, 240.);
        s
    };
    let pending = open().take_revision().unwrap();
    let mut s = open();
    let a = s.target("window-1").unwrap();
    let b = s.target("window-2").unwrap();
    let reader = s.reader();
    let positions = [s.window_position(a), s.window_position(b)];
    let held = [rows(&s, a), rows(&s, b)];
    #[cfg(debug_assertions)]
    let slots = s.core().slot_image();
    let key_region = p
        .regions
        .iter()
        .position(|r| r.parent.is_some_and(|id| crate::lists::enabled(&p, id)))
        .unwrap() as u32;
    for abort in [false, true] {
        if abort {
            let mut ran = false;
            let verdict = s.action_with(ActionsId(0), &[], |turn, _| {
                ran = true;
                assert!(turn.collection(a).is_none());
                Err(CoreFault::BudgetExceeded)
            });
            assert!(ran, "the abort runs after the window is staged");
            assert_eq!(
                verdict,
                Err(ActionError::Core(CoreVerdict::Refused(
                    exact_core::RefusalCause::Fault(CoreFault::BudgetExceeded)
                )))
            );
        } else {
            let refused = s.action(ActionsId(1), &[]).unwrap_err();
            assert!(
                matches!(refused, ActionError::Trap(Trap::Reader {
                site: ReadSite::Region(region), ref cause,
            }) if region == key_region && matches!(**cause, Trap::NonFiniteKey { .. })),
                "{refused:?}"
            );
        }
        assert_eq!(s.target("window-1"), Some(a));
        assert_eq!(s.target("window-2"), Some(b));
        assert_eq!([s.window_position(a), s.window_position(b)], positions);
        assert_eq!([rows(&s, a), rows(&s, b)], held);
        assert_eq!(s.reader().epoch(), reader.epoch());
        #[cfg(debug_assertions)]
        assert_eq!(s.core().slot_image(), slots);
    }
    let next = s.take_revision().unwrap();
    assert_eq!((next.base, next.epoch), (pending.base, pending.epoch));
    assert_eq!(
        next.delta.encode().unwrap(),
        pending.delta.encode().unwrap()
    );
    s.acknowledge(next.epoch).unwrap();
    assert!(s.take_revision().is_none());
    check_exchange_work(&mut s, n, false);
    assert!(s.window_position(a).is_none());
    assert!(s.reader().get(a).is_none());
    for id in &held[0] {
        assert!(s.reader().get(*id).is_none());
        assert!(s.style_reader().list_generation(*id).is_none());
    }
    assert_eq!(s.target("window-2"), Some(b));
    assert!(
        s.list(b).is_some(),
        "the sibling port is no longer registered"
    );
    assert!(
        s.core().scroll_port(b).is_some(),
        "the sibling port has no committed layout"
    );
    assert_eq!(s.window_position(b), positions[1]);
    assert_eq!(rows(&s, b), held[1]);
    drain(&mut s);
    check_exchange_work(&mut s, n, true);
    let remount = s.target("window-1").unwrap();
    assert_ne!(remount, a);
    assert_eq!(s.window_position(remount).unwrap().0, 0.);
    assert_eq!(s.window_position(b), positions[1]);
    assert_eq!(rows(&s, b), held[1]);
    assert!(s.target("row-1-0").is_some());
}

/// The outer fixture renders at most two port declarations. Closing also
/// retires twelve realized rows of four nodes each and two spacers. Reopening
/// reads the new port's N logical keys and builds at most sixteen rows.
fn check_exchange_work(s: &mut Session, n: usize, opening: bool) {
    let before = s.core().table_work().read();
    let start = std::time::Instant::now();
    s.action(ActionsId(0), &[]).unwrap();
    drain(s);
    let after = s.core().table_work().read();
    let keys = after.keys_compared - before.keys_compared;
    let rendered = after.rows_rendered - before.rows_rendered;
    eprintln!(
        "{n} rows per port, opening={opening}: {keys} keys, {rendered} rows, {:?}",
        start.elapsed()
    );
    if cfg!(debug_assertions) {
        let (key_bound, row_bound) = if opening {
            (n as u64 + 256, 18)
        } else {
            (12 * 4 + 2 + 16, 2)
        };
        assert!(keys <= key_bound && rendered <= row_bound);
    }
}

#[test]
fn a_row_local_arm_edit_keeps_other_windows_and_costs_only_its_mounted_row() {
    for n in [64, 512] {
        let p = arm_windows(n);
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
        let a = s.target("window-1").unwrap();
        let b = s.target("window-2").unwrap();
        settle(&mut s, a, 0.);
        settle(&mut s, b, 240.);
        drain(&mut s);
        let kept_b = rows(&s, b);
        let position_b = s.window_position(b);
        let row = s.target("row-1-2").unwrap();
        let grow = s.target("grow-1-2").unwrap();
        let (action, args, context) = s.invocation(grow, EventKind::Press, None).unwrap();
        let old = s.reader().epoch();
        assert!(s
            .invoke(action, &args, context, |_, _| Err(
                CoreFault::BudgetExceeded
            ))
            .is_err());
        assert_eq!(s.reader().epoch(), old);
        assert!(s.target("tall-1-2").is_none());
        assert!(s.take_revision().is_none());
        let before = s.core().table_work().read();
        let timer = std::time::Instant::now();
        s.dispatch(grow, EventKind::Press, None).unwrap();
        drain(&mut s);
        let after = s.core().table_work().read();
        let keys = after.keys_compared - before.keys_compared;
        let renders = after.rows_rendered - before.rows_rendered;
        eprintln!(
            "{n} rows per port: {keys} keys, {renders} rows, {:?}",
            timer.elapsed()
        );
        if cfg!(debug_assertions) {
            assert!(row_edit_bound(keys, renders));
        }
        let tall = s.target("tall-1-2").unwrap();
        assert_eq!(s.target("row-1-2"), Some(row));
        assert!(s.style_reader().list_generation(tall).is_some());
        assert_eq!(s.reader().get(tall).unwrap().frame()[3], 36.);
        settle(&mut s, a, 0.);
        drain(&mut s);
        assert_eq!(s.window_position(a), Some((0., 24. * n as f64 + 24. - 96.)));
        s.dispatch(grow, EventKind::Press, None).unwrap();
        settle(&mut s, a, 0.);
        assert!(s.reader().get(tall).is_none());
        assert!(s.style_reader().list_generation(tall).is_none());
        assert_eq!(s.window_position(a), Some((0., 24. * n as f64 - 96.)));
        assert_eq!(s.window_position(b), position_b);
        assert_eq!(rows(&s, b), kept_b);

        #[cfg(debug_assertions)]
        {
            // Seed an edit that also updates and restores an unrelated row. Its
            // settled content is identical, but all three renders are charged.
            let other = s.target("grow-1-3").unwrap();
            let before = s.core().table_work().read();
            let timer = std::time::Instant::now();
            for id in [grow, other, other] {
                s.dispatch(id, EventKind::Press, None).unwrap();
            }
            drain(&mut s);
            let after = s.core().table_work().read();
            let keys = after.keys_compared - before.keys_compared;
            let renders = after.rows_rendered - before.rows_rendered;
            eprintln!(
                "{n} rows per port with excess work: {keys} keys, {renders} rows, {:?}",
                timer.elapsed()
            );
            assert_eq!(renders, 3);
            assert!(!row_edit_bound(keys, renders));
            assert!(s.target("tall-1-2").is_some());
            assert!(s.target("tall-1-3").is_none());
        }
    }
}

fn row_edit_bound(keys: u64, renders: u64) -> bool {
    keys <= 32 && renders == 1
}

/// A local write in a kept outer row can render and reconcile just that row.
#[test]
fn a_closed_window_arm_keeps_the_outer_filter_incremental() {
    for n in [64, 512] {
        let p = contract::compile(&format!(
            r#"component App
  view
    column position="relative"
      for i in range({n}) key=i
        Row(i=i)
component Row
  props
    i: number
  state count = 0
  state shown = false
  action increment
    count = count + 1
  action show
    shown = true
  view
    column position="relative"
      button press=increment aria-label="Increment" testId=`add-${{i}}` height=12
        text `${{count}}` testId=`count-${{i}}` height=12
      button press=show aria-label="Show" testId=`show-${{i}}` height=12
      if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`port-${{i}}`
          for local in range(32) key=local
            view height=24 testId=`item-${{i}}-${{local}}`
"#
        ))
        .unwrap();
        for seed in [false, true] {
            let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
            drain(&mut s);
            if seed {
                s.state.as_mut().unwrap().region.as_mut().unwrap().rows = None;
            }
            let target = |s: &Session, name: &str| s.target(&format!("{name}-{}", n - 1)).unwrap();
            assert!(s.target(&format!("port-{}", n - 1)).is_none());
            let before = s.core().table_work().read();
            let start = std::time::Instant::now();
            s.dispatch(target(&s, "add"), EventKind::Press, None)
                .unwrap();
            drain(&mut s);
            let after = s.core().table_work().read();
            assert_eq!(s.reader().get(target(&s, "count")).unwrap().text, "1");
            assert_eq!(
                s.reader().get(s.target("count-0").unwrap()).unwrap().text,
                "0"
            );
            let work = (
                after.rows_rendered - before.rows_rendered,
                after.rows_reconciled - before.rows_reconciled,
            );
            eprintln!(
                "{n} outer rows seed={seed}: render/reconcile {work:?} in {:?}",
                start.elapsed()
            );
            if cfg!(debug_assertions) {
                assert_eq!(work == (1, 1), !seed);
            }
            if !seed {
                s.dispatch(target(&s, "show"), EventKind::Press, None)
                    .unwrap();
                let port = target(&s, "port");
                assert!(s.window_position(port).is_some());
                assert!(s.target(&format!("item-{}-31", n - 1)).is_none());
            }
        }
    }
}

/// One local write or one changed cell subscribed to by the last port reaches exactly
/// that port, including the publication and acknowledgement of the edit.
#[test]
fn a_window_edit_visits_only_its_port() {
    for ports in [2, 16] {
        let p = contract::compile(&format!(r#"component App
  state label = "old"
  action change
    label = "new"
  view
    column position="relative"
      button press=change aria-label="Change" testId="change" height=12
      column position="relative"
        for group in range({ports}) key=group
          list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`port-${{group}}`
            for i in range(32) key=i
              column height=24
                Row(group=group, i=i)
                if group == {ports} - 1
                  text label testId=`label-${{i}}` height=12
component Row
  props
    group: number
    i: number
  state count = 0
  action increment
    count = count + 1
  view
    column height=24
      button press=increment aria-label="Increment" testId=`add-${{group}}-${{i}}` height=12
        text `${{count}}` testId=`count-${{group}}-${{i}}` height=12
"#)).unwrap();
        for seed in [false, true] {
            let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
            drain(&mut s);
            for group in 0..ports {
                let port = s.target(&format!("port-{group}")).unwrap();
                assert!(s.window_position(port).is_some());
            }
            let region = s.state.as_mut().unwrap().region.as_mut().unwrap();
            let windows = &mut region
                .program
                .downcast_mut::<forest::Payload>()
                .unwrap()
                .windows;
            windows.scan_ports = seed;
            let name = format!("add-{}-0", ports - 1);
            for (press, shown, value) in [
                (name.as_str(), format!("count-{}-0", ports - 1), "1"),
                ("change", "label-0".into(), "new"),
            ] {
                let node = s.target(press).unwrap();
                let before = s.core().table_work().read();
                let start = std::time::Instant::now();
                s.dispatch(node, EventKind::Press, None).unwrap();
                drain(&mut s);
                let after = s.core().table_work().read();
                let visits = after.ports_visited - before.ports_visited;
                eprintln!(
                    "{ports} ports seed={seed} {press}: {visits} port visits in {:?}",
                    start.elapsed()
                );
                if cfg!(debug_assertions) {
                    assert_eq!(visits, if seed { ports + 1 } else { 1 });
                }
                assert_eq!(
                    s.reader().get(s.target(&shown).unwrap()).unwrap().text,
                    value
                );
            }
        }
    }
}

#[test]
fn a_window_below_two_keyed_rows_keeps_its_port() {
    let p = contract::compile(
        r#"component App
  view
    column position="relative"
      for group in [1] key=group
        column position="relative"
          for section in [2] key=section
            list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="port"
              for i in range(100) key=i
                view height=24 testId=`item-${group}-${section}-${i}`
"#,
    )
    .unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    let port = s.target("port").unwrap();
    assert_eq!(s.window_position(port), Some((0., 2304.)));
    assert!(s.target("item-1-2-0").is_some());
    assert!(s.target("item-1-2-99").is_none());
    settle(&mut s, port, 2304.);
    assert!(s.target("item-1-2-99").is_some());
    assert!(s.target("item-1-2-0").is_none());
}

#[test]
fn kept_windows_and_eager_regions_refuse_in_authored_order() {
    let window = r#"          list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="port"
            for i in range(32) key=(i / divisor)
              view height=24
"#;
    let eager = r#"          column testId="eager"
            for i in [3, 5] key=(i / divisor)
              view height=24
"#;
    for (first, second, name) in [(window, eager, "port"), (eager, window, "eager")] {
        let p = contract::compile(&format!(
            r#"component App
  state divisor = 1
  action zero
    divisor = 0
  view
    column position="relative"
      for group in [1] key=group
        column position="relative"
{first}{second}"#
        ))
        .unwrap();
        let wanted = p
            .regions
            .iter()
            .position(|r| {
                let Some(parent) = r.parent else { return false };
                if name == "port" {
                    crate::lists::enabled(&p, parent)
                } else {
                    p.node(parent).bindings.iter().any(|id| {
                        let b = p.binding(id);
                        b.id == exact_schema::PropId::TestId as u16
                            && crate::literal_value(&p, &b) == Some(Value::str(name))
                    })
                }
            })
            .unwrap() as u32;
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
        drain(&mut s);
        let epoch = s.reader().epoch();
        let refused = s.action(ActionsId(0), &[]).unwrap_err();
        assert!(
            matches!(refused, ActionError::Trap(Trap::Reader {
            site: ReadSite::Region(region), ref cause,
        }) if region == wanted && matches!(**cause, Trap::NonFiniteKey { .. })),
            "{name}: {refused:?}"
        );
        assert_eq!(s.reader().epoch(), epoch);
        assert!(s.take_revision().is_none());
    }
}

#[test]
fn opening_a_window_charges_its_mounted_occurrences() {
    let p = contract::compile(
        r#"component App
  state shown = false
  state name = ""
  action show(id: string)
    shown = true
    name = id
  action rename(id: string)
    name = id
  view
    column
      if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="port"
          for i in range(100) key=i
            view height=24 testId=name
"#,
    )
    .unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    drain(&mut s);
    let epoch = s.reader().epoch();
    let refused = s
        .action(ActionsId(0), &[Value::str(&"x".repeat(5 * 1024 * 1024))])
        .unwrap_err();
    assert!(
        matches!(refused, ActionError::Trap(Trap::Reader { ref cause, .. })
        if matches!(**cause, Trap::ValueTooLarge { .. })),
        "{refused:?}"
    );
    assert!(s.target("port").is_none());
    assert_eq!(s.reader().epoch(), epoch);
    assert!(s.take_revision().is_none());
    s.action(ActionsId(0), &[Value::str("small")]).unwrap();
    let port = s.target("port").unwrap();
    let position = s.window_position(port).unwrap();
    let three_mib = Value::str(&"y".repeat(3 * 1024 * 1024));
    s.action(ActionsId(1), &[three_mib]).unwrap();
    drain(&mut s);
    let epoch = s.reader().epoch();
    assert!(s
        .action(ActionsId(1), &[Value::str(&"x".repeat(5 * 1024 * 1024))])
        .is_err());
    assert_eq!(s.reader().epoch(), epoch);
    assert_eq!(s.window_position(port), Some(position));
    assert!(s.take_revision().is_none());
}

#[test]
fn a_retained_window_edit_charges_both_windows_to_the_same_region() {
    let p = contract::compile(
        r#"component App
  state shown = true
  state name = "small"
  action rename(id: string)
    name = id
  view
    column
      if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="first"
          for i in range(100) key=i
            view height=24 testId=`first-${i}-${name}`
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="second"
          for i in range(100) key=i
            view height=24 testId=`second-${i}-${name}`
"#,
    )
    .unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    drain(&mut s);
    let epoch = s.reader().epoch();
    let before = ["first", "second"].map(|name| {
        let port = s.target(name).unwrap();
        let row = s.target(&format!("{name}-15-small")).unwrap();
        (port, row, s.window_position(port).unwrap())
    });
    let refused = s
        .action(ActionsId(0), &[Value::str(&"x".repeat(3 * 1024 * 1024))])
        .unwrap_err();
    assert!(
        matches!(refused, ActionError::Trap(ref trap)
        if matches!(trap, Trap::ValueTooLarge { .. })
            || matches!(trap, Trap::Reader { cause, .. } if matches!(**cause, Trap::ValueTooLarge { .. }))),
        "{refused:?}"
    );
    assert_eq!(
        s.action_with(ActionsId(0), &[Value::str("aborted")], |_, _| Err(
            CoreFault::BudgetExceeded
        )),
        Err(ActionError::Core(CoreVerdict::Refused(
            exact_core::RefusalCause::Fault(CoreFault::BudgetExceeded)
        )))
    );
    assert_eq!(s.reader().epoch(), epoch);
    assert!(s.take_revision().is_none());
    let name = p
        .slots
        .iter()
        .position(|slot| p.str(slot.name) == "name")
        .unwrap();
    assert_eq!(
        s.slot(exact_plan::SlotsId(name as u32)),
        Some(&Value::str("small"))
    );
    for (name, (port, row, position)) in ["first", "second"].into_iter().zip(before) {
        assert_eq!(s.target(name), Some(port));
        assert_eq!(s.target(&format!("{name}-15-small")), Some(row));
        assert_eq!(s.window_position(port), Some(position));
    }
    s.action(ActionsId(0), &[Value::str("next")]).unwrap();
    assert!(s.target("first-15-next").is_some());
    assert!(s.target("second-15-next").is_some());
}

#[test]
fn kept_windows_refuse_in_the_current_group_order() {
    let p = contract::compile(
        r#"component App:
  state groups = [2, 1]
  state broken = false
  action reverse:
    groups = [1, 2]
  action fail:
    broken = true
  view:
    column position="relative":
      for group in groups key=group:
        column position="relative":
          list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`a-${group}`:
            for i in range(32) key=(i / ((broken && group == 2) ? 0 : 1)):
              view height=24
          list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`b-${group}`:
            for i in range(32) key=(i / ((broken && group == 1) ? 0 : 1)):
              view height=24
"#,
    )
    .unwrap();
    let lists: Vec<_> = p
        .regions
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            r.parent
                .filter(|&parent| crate::lists::enabled(&p, parent))
                .map(|_| i as u32)
        })
        .collect();
    assert_eq!(lists.len(), 2);
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    drain(&mut s);
    for (reverse, expected) in [(false, lists[0]), (true, lists[1])] {
        if reverse {
            s.action(ActionsId(0), &[]).unwrap();
            drain(&mut s);
        }
        let epoch = s.reader().epoch();
        let refused = s.action(ActionsId(1), &[]).unwrap_err();
        assert!(
            matches!(refused, ActionError::Trap(Trap::Reader {
            site: ReadSite::Region(region), ref cause
        }) if region == expected && matches!(**cause, Trap::NonFiniteKey { .. })),
            "{refused:?}"
        );
        assert_eq!(s.reader().epoch(), epoch);
        assert!(s.take_revision().is_none());
    }
}

/// A single reveal adds one subscriber to a cell already read by the other ports.
/// Opening one more port installs one slot and one path even when every old port stays.
#[test]
fn subscriber_and_registry_changes_touch_only_changed_ports() {
    for ports in [2, 16] {
        let p = contract::compile(&format!(
            r#"component App
  state label = "old"
  state opened = false
  action open
    opened = true
  action rename
    label = "new"
  view
    column position="relative"
      column position="relative"
        for group in range({total}) key=group
          column position="relative"
            if group < {ports} || opened
              list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId=`port-${{group}}`
                for i in range(32) key=i
                  Row(group=group, i=i, label=label)

component Row
  props
    group: number
    i: number
    label: string
  state revealed = false
  action reveal
    revealed = true
  view
    column height=24
      button press=reveal aria-label="Reveal" testId=`reveal-${{group}}-${{i}}` height=12
      if group != {last} || revealed
        text label testId=`label-${{group}}-${{i}}` height=12
"#,
            total = ports + 1,
            last = ports - 1
        ))
        .unwrap();
        for seed in [false, true] {
            sample_port_edits(&p, ports, seed);
        }
    }
}

fn sample_port_edits(p: &Plan, ports: usize, seed: bool) {
    let mut s = crate::boot(p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    drain(&mut s);
    s.state
        .as_mut()
        .unwrap()
        .region
        .as_mut()
        .unwrap()
        .program
        .downcast_mut::<forest::Payload>()
        .unwrap()
        .windows
        .copy_port_indexes = seed;
    let id = s.target(&format!("reveal-{}-0", ports - 1)).unwrap();
    let shown = format!("label-{}-0", ports - 1);
    assert!(s.target(&shown).is_none());
    let target = |s: &Session, group| s.target(&format!("port-{group}"));
    let held: Vec<_> = (0..ports).map(|i| target(&s, i).unwrap()).collect();
    let label_cell = p
        .slots
        .iter()
        .position(|slot| slot.owner.is_none() && p.str(slot.name) == "label")
        .unwrap();
    let entries = |s: &Session| s.windows().unwrap().index_entries(held[0], label_cell);
    let before_entries = entries(&s);
    assert!(target(&s, ports).is_none());
    let before = s.core().table_work().read();
    let timer = std::time::Instant::now();
    s.dispatch(id, EventKind::Press, None).unwrap();
    drain(&mut s);
    let after = s.core().table_work().read();
    let added = after.port_subscriber_entries - before.port_subscriber_entries;
    let after_entries = entries(&s);
    assert_eq!(before_entries[..2], after_entries[..2]);
    assert_eq!(before_entries[2] == after_entries[2], !seed);
    eprintln!(
        "{ports} ports seed={seed}: {added} subscriber entries in {:?}",
        timer.elapsed()
    );
    if cfg!(debug_assertions) {
        assert_eq!(added == 1, !seed);
        assert_eq!(added, if seed { ports as u64 } else { 1 });
        assert_eq!(after.port_registry_entries, before.port_registry_entries);
    }
    let label = |s: &Session| s.reader().get(s.target(&shown).unwrap()).unwrap().text;
    assert_eq!(label(&s), "old");
    s.action(ActionsId(1), &[]).unwrap();
    assert_eq!(label(&s), "new");
    drain(&mut s);

    let before = s.core().table_work().read();
    let before_entries = entries(&s);
    let timer = std::time::Instant::now();
    s.action(ActionsId(0), &[]).unwrap();
    drain(&mut s);
    let after = s.core().table_work().read();
    let touched = after.port_registry_entries - before.port_registry_entries;
    for (before, after) in before_entries.into_iter().zip(entries(&s)) {
        assert_eq!(before == after, !seed);
    }
    eprintln!(
        "{ports} ports seed={seed}: {touched} registry entries in {:?}",
        timer.elapsed()
    );
    if cfg!(debug_assertions) {
        assert_eq!(touched == 2, !seed);
        assert_eq!(touched, if seed { 2 * (ports as u64 + 1) } else { 2 });
    }
    let port = target(&s, ports).unwrap();
    assert_eq!(s.window_position(port), Some((0., 672.)));
    for (i, id) in held.into_iter().enumerate() {
        assert_eq!(target(&s, i), Some(id));
        assert_eq!(s.window_position(id), Some((0., 672.)));
    }
}

#[test]
fn row_charge_rejects_overflow_and_keeps_the_exact_limit() {
    let p = contract::compile(DOC).unwrap();
    let s = crate::boot(&p, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    let list = s.list(s.target("list").unwrap()).unwrap();
    let max = exact_plan::strings::MAX_STRING;
    let row = 32 * 1024 * 1024;
    assert_eq!(list.charge_row(row, row, max), Ok(max));
    for (total, added) in [(max, 1), (2, u32::MAX as usize), (2, usize::MAX)] {
        assert!(
            matches!(list.charge_row(total, added, max), Err(Trap::Reader {
            site: ReadSite::Region(region), cause,
        }) if region == list.site.region && matches!(*cause, Trap::ValueTooLarge { .. }))
        );
    }
}

mod ordered_turns_tests;
mod page_tests;
mod streaming_tests;

#[test]
fn scrolling_after_paging_does_not_copy_the_page() {
    let plan = contract::compile(DOC).unwrap();
    let mut s = crate::boot(&plan, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
    let id = s.target("list").unwrap();
    s.action(ActionsId(0), &[numbers(0..100)]).unwrap();
    settle(&mut s, id, 720.);
    s.action(ActionsId(0), &[numbers(0..40_000)]).unwrap();
    let bytes = sample(&mut s, |s| settle(s, id, 744.)[0])[4];
    assert!(bytes <= 524288, "{bytes} bytes");
    assert_eq!(s.window_position(id).unwrap().0, 744.);
}

#[test]
fn quiet_band_checks_the_applied_height_after_a_highlight_change() {
    for (height, quiet) in [("24", true), ("(taller ? 25 : 24)", false)] {
        let row = format!(
            r#"view height={height} background-color=(taller ? "-exact-fill" : "-exact-background")"#
        );
        let doc = DOC.replace("view height=(taller ? 25 : 24)", &row);
        let p = Plan::decode(&contract::compile(&doc).unwrap().encode()).unwrap();
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..200)]).unwrap();
        settle(&mut s, id, 0.);
        let original = s.window_quiet_interval(id).unwrap();
        s.action(ActionsId(1), &[]).unwrap();
        assert!(s.window_remeasures(id));
        assert_eq!(s.window_quiet_interval(id), quiet.then_some(original));
    }
}

#[test]
fn quiet_band_returns_when_a_small_step_leaves_a_jump_landing() {
    let p = Plan::decode(&contract::compile(DOC).unwrap().encode()).unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
    let id = s.target("list").unwrap();
    s.action(ActionsId(0), &[numbers(0..200)]).unwrap();
    settle(&mut s, id, 0.);
    settle(&mut s, id, 960.);
    assert!(s.window_quiet_interval(id).is_none());
    settle(&mut s, id, 984.);
    let (lo, hi) = s.window_quiet_interval(id).expect("resumed movement");
    assert!(lo < 984. && hi > 984.);
}

#[test]
fn painting_a_row_does_not_copy_its_unchanged_child_strings() {
    let allocations = |len| {
        // Use a shared value so the bracket counts placement, not literal construction.
        let doc = DOC
            .replace("  state taller", &format!("  state label = \"{}\"\n  state taller", "x".repeat(len)))
            .replace(
                "view height=(taller ? 25 : 24)",
                "view height=24 background-color=(taller ? \"-exact-fill\" : \"-exact-background\")\n          text label",
            );
        let p = Plan::decode(&contract::compile(&doc).unwrap().encode()).unwrap();
        let mut s = crate::boot(&p, 1, Constraints::new(120 * 64, 96 * 64)).unwrap();
        let id = s.target("list").unwrap();
        s.action(ActionsId(0), &[numbers(0..200)]).unwrap();
        settle(&mut s, id, 0.);
        let expected = rows(&s, id);
        let (_, bytes) = super::super::work_tests::allocation_work(|| {
            s.action(ActionsId(1), &[]).unwrap();
        });
        assert_eq!(rows(&s, id), expected);
        (bytes, expected.len())
    };
    let (short, count) = allocations(8);
    let (long, _) = allocations(2048);
    assert!(long <= short + 512, "{short} to {long} in {count} rows");
}
