use exact_core as engine;
#[path = "demand_phases/seeds.rs"]
mod seeds;

use exact_core::{
    demand::{DemandValue::Int, Expr, RootKind, TurnPhase},
    CoreSession,
};

#[test]
fn action_snapshot_and_merged_layout_read() {
    let mut session = CoreSession::new(1);
    let source = session.source(Int(3)).unwrap();
    let derived = session.derive(Expr::Read(source)).unwrap();
    session
        .turn(|turn| {
            let snapshot = turn.revision();
            assert_eq!(turn.phase(), TurnPhase::ActionSnapshot);
            assert_eq!(turn.read_cell(derived)?, Int(3));
            turn.write_cell(source, Int(4))?;
            assert_eq!(turn.read_cell(derived)?, Int(3));
            turn.retain(derived, RootKind::MountedBinding)?;
            turn.into_view(|query| {
                assert!(query.revision() > snapshot);
                assert_eq!(query.read_cell(derived)?, Int(4));
                assert_eq!(query.layout_constraint(derived)?, Int(4));
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(session.committed(derived).unwrap().value, Int(4));
}

use exact_core::{
    demand::{CellId, DemandValue, DemandValue::Bool},
    CoreFault, CoreVerdict, RefusalCause, Turn,
};
use RootKind::{IntoView, LayoutConstraint, MountedBinding, Settlement};

fn refused(fault: CoreFault) -> CoreVerdict {
    CoreVerdict::Refused(RefusalCause::Fault(fault))
}

// The oracle recursively interprets each occurrence, including both arms of a
// diamond when reached. It has no persistent reads, stamps, edges or memos.
#[derive(Clone, Copy)]
enum Definition {
    Value(DemandValue),
    Body(Expr),
}

#[derive(Clone, Default)]
struct Oracle(Vec<Definition>);

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    result: Result<DemandValue, CoreFault>,
    reads: Vec<(CellId, CellId)>,
}

impl Oracle {
    fn source(&mut self, s: &mut CoreSession, v: DemandValue) -> CellId {
        let id = s.source(v).unwrap();
        assert_eq!(id.0, self.0.len());
        self.0.push(Definition::Value(v));
        id
    }
    fn derive(&mut self, s: &mut CoreSession, expr: Expr) -> CellId {
        let id = s.derive(expr).unwrap();
        assert_eq!(id.0, self.0.len());
        self.0.push(Definition::Body(expr));
        id
    }
    fn write(&mut self, id: CellId, v: DemandValue) {
        self.0[id.0] = Definition::Value(v);
    }
    fn observe(&self, id: CellId) -> Observation {
        let mut reads = Vec::new();
        let result = self.eval(id, &mut Vec::new(), &mut reads);
        Observation { result, reads }
    }
    fn eval(
        &self,
        id: CellId,
        stack: &mut Vec<CellId>,
        reads: &mut Vec<(CellId, CellId)>,
    ) -> Result<DemandValue, CoreFault> {
        fn integer(v: DemandValue) -> Result<i64, CoreFault> {
            if let Int(i) = v {
                Ok(i)
            } else {
                Err(CoreFault::TypeMismatch)
            }
        }
        fn boolean(v: DemandValue) -> Result<bool, CoreFault> {
            if let Bool(b) = v {
                Ok(b)
            } else {
                Err(CoreFault::TypeMismatch)
            }
        }
        if stack.contains(&id) {
            return Err(CoreFault::CycleDetected);
        }
        stack.push(id);
        let mut read = |child| {
            reads.push((id, child));
            self.eval(child, stack, reads)
        };
        let v = match self.0.get(id.0).ok_or(CoreFault::OutOfBounds)? {
            Definition::Value(v) => *v,
            Definition::Body(expr) => match *expr {
                Expr::Read(a) => read(a)?,
                Expr::Add(a, b) => Int(integer(read(a)?)?
                    .checked_add(integer(read(b)?)?)
                    .ok_or(CoreFault::IntegerOverflow)?),
                Expr::Divide(a, b) => {
                    let x = integer(read(a)?)?;
                    let y = integer(read(b)?)?;
                    if y == 0 {
                        return Err(CoreFault::DivByZero);
                    }
                    Int(x.checked_div(y).ok_or(CoreFault::IntegerOverflow)?)
                }
                Expr::Equal(a, b) => Bool(read(a)? == read(b)?),
                Expr::If { guard, yes, no } => {
                    let selected = if boolean(read(guard)?)? { yes } else { no };
                    read(selected)?
                }
                Expr::And(a, b) => Bool(boolean(read(a)?)? && boolean(read(b)?)?),
                Expr::Or(a, b) => Bool(boolean(read(a)?)? || boolean(read(b)?)?),
                Expr::Index { index, first, len } => {
                    let i = integer(read(index)?)?;
                    let i = usize::try_from(i)
                        .ok()
                        .filter(|&i| i < len)
                        .ok_or(CoreFault::OutOfBounds)?;
                    read(CellId(
                        first.0.checked_add(i).ok_or(CoreFault::OutOfBounds)?,
                    ))?
                }
            },
        };
        stack.pop();
        Ok(v)
    }
}

// Expand the graph's ordered direct reads into the oracle's logical read trace.
fn observe(
    id: CellId,
    result: Result<DemandValue, CoreFault>,
    edges: impl Fn(CellId) -> [Option<CellId>; 2],
) -> Observation {
    fn walk(
        id: CellId,
        stack: &mut Vec<CellId>,
        reads: &mut Vec<(CellId, CellId)>,
        edges: &impl Fn(CellId) -> [Option<CellId>; 2],
    ) {
        if stack.contains(&id) {
            return;
        }
        stack.push(id);
        for input in edges(id).into_iter().flatten() {
            reads.push((id, input));
            walk(input, stack, reads, edges);
        }
        stack.pop();
    }
    let mut reads = Vec::new();
    walk(id, &mut Vec::new(), &mut reads, &edges);
    Observation { result, reads }
}
fn action_parity(t: &mut Turn<'_>, model: &Oracle, id: CellId) -> Result<DemandValue, CoreFault> {
    let result = t.read_cell(id);
    assert_eq!(observe(id, result, |i| t.read_trace(i)), model.observe(id));
    result
}
fn committed_parity(s: &CoreSession, model: &Oracle, id: CellId) {
    assert_eq!(
        observe(id, Ok(s.committed(id).unwrap().value), |i| s
            .direct_reads(i)),
        model.observe(id)
    );
}

#[test]
fn hosted_diamond_and_phase_parity() {
    let mut s = CoreSession::new(2);
    let mut before = Oracle::default();
    let x = before.source(&mut s, Int(2));
    let shared = before.derive(&mut s, Expr::Add(x, x));
    let a = before.derive(&mut s, Expr::Read(shared));
    let b = before.derive(&mut s, Expr::Add(shared, x));
    let sum = before.derive(&mut s, Expr::Add(a, b));
    let node = s.turn(|t| t.create_text("initial")).unwrap();
    let binding = s.text_binding(sum, node).unwrap();
    s.turn(|t| t.retain(binding, MountedBinding)).unwrap();
    let rev = s.take_revision().unwrap();
    s.acknowledge(rev.epoch).unwrap();
    let mut after = before.clone();
    after.write(x, Int(3));
    #[cfg(debug_assertions)]
    let initial = s.body_count(shared).unwrap();
    let snapshot = s.reader();
    s.turn(|t| {
        action_parity(t, &before, sum)?;
        t.write_cell(x, Int(3))?;
        action_parity(t, &before, sum)?;
        t.into_view(|q| {
            let actual = q.read_cell(sum);
            assert_eq!(
                observe(sum, actual, |i| q.read_trace(i)),
                after.observe(sum)
            );
            q.layout_constraint(sum)?;
            Ok(())
        })
    })
    .unwrap();
    committed_parity(&s, &after, sum);
    #[cfg(debug_assertions)]
    assert_eq!(s.body_count(shared), Some(initial + 1));
    assert_eq!(snapshot.get(node).unwrap().text, "10");
    assert_eq!(s.reader().get(node).unwrap().text, "15");
    assert_eq!(s.take_revision().unwrap().delta.records().count(), 1);
}

#[test]
fn guarded_divide_and_live_trap() {
    let mut s = CoreSession::new(3);
    let mut model = Oracle::default();
    let cond = model.source(&mut s, Bool(true));
    let x = model.source(&mut s, Int(12));
    let y = model.source(&mut s, Int(3));
    let zero = model.source(&mut s, Int(0));
    let div = model.derive(&mut s, Expr::Divide(x, y));
    let branch = model.derive(
        &mut s,
        Expr::If {
            guard: cond,
            yes: div,
            no: zero,
        },
    );
    s.turn(|t| t.retain(branch, Settlement)).unwrap();
    committed_parity(&s, &model, branch);
    let bodies = s.body_count(div);
    model.write(y, Int(0));
    model.write(cond, Bool(false));
    s.turn(|t| {
        t.write_cell(y, Int(0))?;
        t.write_cell(cond, Bool(false))
    })
    .unwrap();
    committed_parity(&s, &model, branch);
    assert_eq!(s.body_count(div), bodies);
    assert!(s.committed(div).is_none());
    assert_eq!(
        s.turn(|t| action_parity(t, &model, div)),
        Err(refused(CoreFault::DivByZero))
    );
    assert_eq!(
        s.turn(|t| t.retain(div, MountedBinding)),
        Err(refused(CoreFault::DivByZero))
    );
    assert_eq!(s.root_count(div, MountedBinding), 0);
    model.write(y, Int(4));
    s.turn(|t| {
        t.write_cell(y, Int(4))?;
        t.retain(div, MountedBinding)
    })
    .unwrap();
    committed_parity(&s, &model, div);
    assert_eq!(s.committed(div).unwrap().value, Int(3));
}

#[test]
fn cycle_and_dynamic_guards_match_uncached_evaluation() {
    let mut s = CoreSession::new(4);
    let mut m = Oracle::default();
    let guard = m.source(&mut s, Bool(false));
    let index = m.source(&mut s, Int(0));
    let good = m.source(&mut s, Bool(true));
    let cycle = m.derive(&mut s, Expr::Read(CellId(good.0 + 1)));
    let indexed = m.derive(
        &mut s,
        Expr::Index {
            index,
            first: good,
            len: 2,
        },
    );
    let and = m.derive(&mut s, Expr::And(guard, cycle));
    let or = m.derive(&mut s, Expr::Or(good, cycle));
    s.turn(|t| {
        for id in [and, or, indexed] {
            action_parity(t, &m, id)?;
            t.retain(id, Settlement)?;
        }
        Ok(())
    })
    .unwrap();
    for id in [and, or, indexed] {
        committed_parity(&s, &m, id);
    }
    assert_eq!(
        s.turn(|t| action_parity(t, &m, cycle)),
        Err(refused(CoreFault::CycleDetected))
    );
    m.write(index, Int(1));
    assert_eq!(
        s.turn(|t| {
            t.write_cell(index, Int(1))?;
            t.into_view(|q| {
                let result = q.read_cell(indexed);
                assert_eq!(
                    observe(indexed, result, |id| q.read_trace(id)),
                    m.observe(indexed)
                );
                result
            })
        }),
        Err(refused(CoreFault::CycleDetected))
    );
    assert_eq!(
        s.turn(|t| t.write_cell(guard, Bool(true))),
        Err(refused(CoreFault::CycleDetected))
    );
    assert_eq!(s.committed(index).unwrap().value, Int(0));
}

#[test]
fn layout_read_without_reverse_edge() {
    let mut s = CoreSession::new(5);
    let width = s.source(Int(50)).unwrap();
    let constraint = s.derive(Expr::Read(width)).unwrap();
    s.turn(|t| {
        t.into_view(|q| {
            q.read_cell(constraint)?;
            q.layout_constraint(constraint)?;
            assert_eq!(q.root_count(constraint, IntoView), 1);
            assert_eq!(q.root_count(constraint, LayoutConstraint), 1);
            Ok(())
        })?;
        assert_eq!(t.root_count(constraint, IntoView), 0);
        assert_eq!(t.root_count(constraint, LayoutConstraint), 1);
        Ok(())
    })
    .unwrap();
    s.turn(|t| t.write_cell(width, Int(70))).unwrap();
    let changes = s.demand_changes();
    assert!(
        matches!(changes,[c] if c.cell == constraint && c.sample.value == Int(70) && c.kind == LayoutConstraint)
    );
    s.turn(|t| t.release(constraint, LayoutConstraint)).unwrap();
    assert!(s.committed(constraint).is_none());
    let b = s.body_count(constraint);
    s.turn(|t| t.write_cell(width, Int(80))).unwrap();
    assert_eq!(s.body_count(constraint), b);
    assert!(s.demand_changes().is_empty());
}

#[test]
fn refused_turn_then_different_writes() {
    assert!(seeds::clock_history(|_, _| {}));
    let mut s = CoreSession::new(6);
    let x = s.source(Int(2)).unwrap();
    let sum = s.derive(Expr::Add(x, x)).unwrap();
    s.turn(|t| t.retain(sum, MountedBinding)).unwrap();
    let original = s.committed(sum);
    let clocks = s.clocks();
    let last_changes = s.demand_changes().to_vec();
    s.limits().committed_effects = 0;
    let expect_refusal = |s: &mut CoreSession, value| {
        s.turn(|t| {
            t.write_cell(x, Int(value))?;
            t.propose_effect(1)?;
            t.into_view(|q| {
                assert_eq!(q.read_cell(sum)?, Int(2 * value));
                Ok(())
            })
        })
    };
    // Refuse in prepare, after final verification and journaling. The mark on
    // the frontier and the first-touch mark both survive this replay.
    assert_eq!(
        expect_refusal(&mut s, 7),
        Err(refused(CoreFault::AllocationRefused))
    );
    let burned = s.clocks();
    assert!(burned.0 > clocks.0 && burned.1 > clocks.1);
    assert_eq!(s.demand_changes(), last_changes);
    assert_eq!(s.committed(sum), original);
    assert_eq!(
        expect_refusal(&mut s, 11),
        Err(refused(CoreFault::AllocationRefused))
    );
    assert_eq!(s.committed(x).unwrap().value, Int(2));
    let refused_clock = s.clocks().0;
    s.turn(|t| {
        assert!(t.revision() > refused_clock);
        assert_eq!(t.read_cell(sum)?, Int(4));
        t.write_cell(x, Int(13))
    })
    .unwrap();
    assert_eq!(s.committed(sum).unwrap().value, Int(26));
    assert!(s.committed(sum).unwrap().changed_at > refused_clock);
    assert!(s.effects().is_empty());
}

#[test]
fn net_equal_stamp_and_intermediate_query_mutation() {
    assert!(seeds::net_equal(|_, _| {}));
    let mut s = CoreSession::new(7);
    s.limits().query_writes = 1;
    let x = s.source(Int(1)).unwrap();
    let node = s.turn(|t| t.create_text("initial")).unwrap();
    let binding = s.text_binding(x, node).unwrap();
    s.turn(|t| t.retain(binding, MountedBinding)).unwrap();
    let rev = s.take_revision().unwrap();
    s.acknowledge(rev.epoch).unwrap();
    let original = (s.committed(x), s.committed(binding));
    let count = s.demand_counters().notifications;
    s.turn(|t| {
        t.write_cell(x, Int(99))?;
        t.into_view(|q| {
            let r = q.revision();
            assert_eq!(q.layout_constraint(binding)?, Int(99));
            q.write_cell(x, Int(1))?;
            assert!(q.revision() > r);
            assert_eq!(q.read_cell(binding)?, Int(1));
            Ok(())
        })
    })
    .unwrap();
    assert_eq!((s.committed(x), s.committed(binding)), original);
    assert_eq!(s.demand_counters().notifications, count);
    assert!(s.demand_changes().is_empty());
    assert!(s.take_revision().is_none());
}

#[test]
fn high_fanout_cutoff_precedes_reader_invalidation() {
    let mut s = CoreSession::new(8);
    let value = s.source(Int(1)).unwrap();
    let zero = s.source(Int(0)).unwrap();
    let predicate = s.derive(Expr::Equal(value, zero)).unwrap();
    let readers: Vec<_> = (0..10_000)
        .map(|_| s.derive(Expr::Read(predicate)).unwrap())
        .collect();
    s.turn(|t| {
        for &id in &readers {
            t.retain(id, MountedBinding)?;
        }
        Ok(())
    })
    .unwrap();
    #[cfg(debug_assertions)]
    let before = s.demand_counters();
    s.turn(|t| t.write_cell(value, Int(2))).unwrap();
    #[cfg(debug_assertions)]
    let after = s.demand_counters();
    #[cfg(debug_assertions)]
    assert_eq!(after.frontier_marks - before.frontier_marks, 1);
    #[cfg(debug_assertions)]
    assert_eq!(after.early_cutoffs - before.early_cutoffs, 1);
    #[cfg(debug_assertions)]
    assert_eq!(after.bodies_executed - before.bodies_executed, 1);
    assert!(s.demand_changes().is_empty());
    s.turn(|t| t.write_cell(value, Int(0))).unwrap();
    assert_eq!(s.demand_changes().len(), 10_000);
}

#[test]
fn selective_edit_is_flat_and_retirement_visits_only_detached_edges() {
    for n in [10, 100, 1_000, 10_000] {
        let mut s = CoreSession::new(9);
        let x = s.source(Int(0)).unwrap();
        let ids: Vec<_> = (0..n).map(|_| s.derive(Expr::Read(x)).unwrap()).collect();
        for (value, id) in [ids[0], ids[n / 2], ids[n - 1]].into_iter().enumerate() {
            s.turn(|t| t.retain(id, Settlement)).unwrap();
            #[cfg(debug_assertions)]
            let before = s.demand_counters();
            s.turn(|t| t.write_cell(x, Int(value as i64 + 1))).unwrap();
            #[cfg(debug_assertions)]
            let after = s.demand_counters();
            #[cfg(debug_assertions)]
            assert_eq!(after.dormant_bodies_executed, 0);
            #[cfg(debug_assertions)]
            assert_eq!(after.frontier_marks - before.frontier_marks, 1);
            #[cfg(debug_assertions)]
            assert_eq!(after.bodies_executed - before.bodies_executed, 1);
            #[cfg(debug_assertions)]
            assert_eq!(after.notifications - before.notifications, 1);
            #[cfg(debug_assertions)]
            assert_eq!(s.body_count(id), Some(2));
            s.turn(|t| t.release(id, Settlement)).unwrap();
            #[cfg(debug_assertions)]
            assert_eq!(s.demand_counters().retired_edges - after.retired_edges, 1);
            assert!(s.committed(id).is_none());
        }
    }
}

#[test]
fn observer_refuses_layout_teardown_that_drops_the_shared_edge() {
    fn observes_layout(drop_shared: bool) -> bool {
        let mut s = CoreSession::new(13);
        let x = s.source(Int(0)).unwrap();
        let width = s.derive(Expr::Read(x)).unwrap();
        s.turn(|t| {
            t.into_view(|q| {
                q.layout_constraint(width)?;
                q.read_cell(width)?;
                Ok(())
            })
        })
        .unwrap();
        s.turn(|t| {
            if drop_shared {
                t.release(width, LayoutConstraint)?;
            }
            t.write_cell(x, Int(2))
        })
        .unwrap();
        matches!(s.demand_changes(), [change] if change.cell == width && change.kind == LayoutConstraint && change.sample.value == Int(2))
    }
    assert!(observes_layout(false));
    assert!(!observes_layout(true));
}

#[test]
fn observer_refuses_eager_unread_trap() {
    fn agrees(eager: bool) -> bool {
        let mut s = CoreSession::new(14);
        let mut m = Oracle::default();
        let guard = m.source(&mut s, Bool(true));
        let zero = m.source(&mut s, Int(0));
        let div = m.derive(&mut s, Expr::Divide(zero, zero));
        let root = m.derive(
            &mut s,
            Expr::If {
                guard,
                yes: zero,
                no: div,
            },
        );
        let expected = m.observe(root);
        let observed = s.turn(|t| {
            if eager {
                t.read_cell(div)?;
            }
            t.read_cell(root)
        });
        observed == expected.result.map_err(refused)
    }
    assert!(agrees(false));
    assert!(!agrees(true));
}

#[test]
fn guarded_fanout_proves_one_live_path_before_cutoff() {
    let mut s = CoreSession::new(15);
    let guard = s.source(Bool(true)).unwrap();
    let x = s.source(Int(1)).unwrap();
    let zero = s.source(Int(0)).unwrap();
    let pred = s.derive(Expr::Equal(x, zero)).unwrap();
    let roots: Vec<_> = (0..10_000)
        .map(|_| s.derive(Expr::And(guard, pred)).unwrap())
        .collect();
    s.turn(|t| {
        for &id in &roots {
            t.retain(id, MountedBinding)?;
        }
        Ok(())
    })
    .unwrap();
    #[cfg(debug_assertions)]
    let before = s.demand_counters();
    s.turn(|t| t.write_cell(x, Int(2))).unwrap();
    #[cfg(debug_assertions)]
    let after = s.demand_counters();
    #[cfg(debug_assertions)]
    assert_eq!(after.frontier_marks - before.frontier_marks, 1);
    #[cfg(debug_assertions)]
    assert_eq!(after.bodies_executed - before.bodies_executed, 1);
    #[cfg(debug_assertions)]
    assert_eq!(after.guard_rechecks - before.guard_rechecks, 1);
}

#[test]
fn refused_rewire_restores_forward_and_reverse_edges() {
    let mut s = CoreSession::new(16);
    let guard = s.source(Bool(true)).unwrap();
    let a = s.source(Int(1)).unwrap();
    let b = s.source(Int(2)).unwrap();
    let arm = s
        .derive(Expr::If {
            guard,
            yes: a,
            no: b,
        })
        .unwrap();
    s.turn(|t| t.retain(arm, Settlement)).unwrap();
    s.limits().committed_effects = 0;
    assert_eq!(
        s.turn(|t| {
            t.write_cell(guard, Bool(false))?;
            t.propose_effect(1)
        }),
        Err(refused(CoreFault::AllocationRefused))
    );
    assert_eq!(s.direct_reads(arm), [Some(guard), Some(a)]);
    let marks = s.demand_counters().frontier_marks;
    s.turn(|t| t.write_cell(b, Int(5))).unwrap();
    assert_eq!(s.demand_counters().frontier_marks, marks);
    s.turn(|t| t.write_cell(a, Int(7))).unwrap();
    assert_eq!(s.committed(arm).unwrap().value, Int(7));
}

#[test]
fn action_cannot_reopen_after_queries_and_query_budget_is_reserved_at_admission() {
    let mut s = CoreSession::new(17);
    let x = s.source(Int(1)).unwrap();
    s.limits().query_writes = 1;
    s.limits().clock_ceiling = 3;
    assert_eq!(
        s.turn::<()>(|_| panic!("admission exhausted")),
        Err(CoreVerdict::ResourceExhausted)
    );
    assert_eq!(s.clocks().0 .0, 0);
    s.limits().clock_ceiling = 4;
    assert_eq!(
        s.turn(|t| {
            t.into_view(|q| q.write_cell(x, Int(2)))?;
            let _ignored = t.write_cell(x, Int(3));
            Ok(())
        }),
        Err(refused(CoreFault::InvalidPhase))
    );
    assert_eq!(s.committed(x).unwrap().value, Int(1));
}

#[test]
fn dynamic_subscript_and_conditional_edits_match_the_committed_oracle_after_refusal() {
    let mut s = CoreSession::new(18);
    let mut committed = Oracle::default();
    let cond = committed.source(&mut s, Bool(true));
    let index = committed.source(&mut s, Int(0));
    let x = committed.source(&mut s, Int(8));
    let y = committed.source(&mut s, Int(2));
    let sum = committed.derive(&mut s, Expr::Add(x, y));
    let div = committed.derive(&mut s, Expr::Divide(x, y));
    assert_eq!(div.0, sum.0 + 1);
    let choice = committed.derive(
        &mut s,
        Expr::Index {
            index,
            first: sum,
            len: 2,
        },
    );
    let root = committed.derive(
        &mut s,
        Expr::If {
            guard: cond,
            yes: choice,
            no: x,
        },
    );
    s.turn(|t| t.retain(root, Settlement)).unwrap();
    let mut refusals = 0;
    for i in 0..72 {
        let mut candidate = committed.clone();
        let writes = [
            (cond, Bool(i % 3 != 0)),
            (index, Int((i / 3) % 3)),
            (y, Int((i / 2) % 3)),
        ];
        for (id, v) in writes {
            candidate.write(id, v);
        }
        let expected = candidate.observe(root);
        let result = s.turn(|t| {
            action_parity(t, &committed, root)?;
            for (id, v) in writes {
                t.write_cell(id, v)?;
            }
            if i % 2 == 0 {
                t.into_view(|q| {
                    let value = q.read_cell(root);
                    assert_eq!(observe(root, value, |id| q.read_trace(id)), expected);
                    value.map(|_| ())
                })?;
            }
            Ok(())
        });
        assert_eq!(result, expected.result.map(|_| ()).map_err(refused));
        if result.is_ok() {
            committed = candidate;
        } else {
            refusals += 1;
        }
        committed_parity(&s, &committed, root);
    }
    assert!(refusals > 0);
}
