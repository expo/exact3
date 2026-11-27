//! Typed scalar cells and their ordered, phase-local verification (LLP 1190 C2).
mod edges;
mod phases;

use crate::journal::{DedupStamp, Revision, TouchStamp, TxnJournal};
use crate::{CoreFault, SlotId};
use alloc::vec::Vec;
pub use phases::ViewQuery;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemandValue {
    Int(i64),
    Bool(bool),
}
impl DemandValue {
    fn integer(self) -> Result<i64, CoreFault> {
        match self {
            Self::Int(v) => Ok(v),
            _ => Err(CoreFault::TypeMismatch),
        }
    }
    fn boolean(self) -> Result<bool, CoreFault> {
        match self {
            Self::Bool(v) => Ok(v),
            _ => Err(CoreFault::TypeMismatch),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Expr {
    Read(CellId),
    Add(CellId, CellId),
    Divide(CellId, CellId),
    Equal(CellId, CellId),
    If {
        guard: CellId,
        yes: CellId,
        no: CellId,
    },
    And(CellId, CellId),
    Or(CellId, CellId),
    /// The index selects a cell from a contiguous plan-declared range.
    Index {
        index: CellId,
        first: CellId,
        len: usize,
    },
}
impl Expr {
    fn guarded(self) -> bool {
        matches!(
            self,
            Self::If { .. } | Self::And(..) | Self::Or(..) | Self::Index { .. }
        )
    }
    fn first(self) -> CellId {
        match self {
            Self::Read(a)
            | Self::Add(a, _)
            | Self::Divide(a, _)
            | Self::Equal(a, _)
            | Self::And(a, _)
            | Self::Or(a, _) => a,
            Self::If { guard, .. } => guard,
            Self::Index { index, .. } => index,
        }
    }

    // Shared by execution and by the scheduler's live-path proof. Validate the
    // first operand before giving authority to execute the second.
    fn second(self, first: DemandValue) -> Result<Option<CellId>, CoreFault> {
        Ok(match self {
            Self::Read(_) => None,
            Self::Add(_, b) | Self::Divide(_, b) => {
                first.integer()?;
                Some(b)
            }
            Self::Equal(_, b) => Some(b),
            Self::If { yes, no, .. } => Some(if first.boolean()? { yes } else { no }),
            Self::And(_, b) => first.boolean()?.then_some(b),
            Self::Or(_, b) => (!first.boolean()?).then_some(b),
            Self::Index {
                first: base, len, ..
            } => {
                let i = usize::try_from(first.integer()?).map_err(|_| CoreFault::OutOfBounds)?;
                if i >= len {
                    return Err(CoreFault::OutOfBounds);
                }
                Some(CellId(base.0.checked_add(i).ok_or(CoreFault::OutOfBounds)?))
            }
        })
    }
    fn eval(
        self,
        mut read: impl FnMut(CellId) -> Result<DemandValue, CoreFault>,
    ) -> Result<DemandValue, CoreFault> {
        use DemandValue::{Bool, Int};
        let a = read(self.first())?;
        let Some(id) = self.second(a)? else {
            return Ok(a);
        };
        let b = read(id)?;
        Ok(match self {
            Self::Add(..) => Int(a
                .integer()?
                .checked_add(b.integer()?)
                .ok_or(CoreFault::IntegerOverflow)?),
            Self::Divide(..) => Int(crate::vm::checked_divide(a.integer()?, b.integer()?)?),
            Self::Equal(..) => Bool(a == b),
            Self::And(..) | Self::Or(..) => Bool(b.boolean()?),
            _ => b,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    Action,
    Settlement,
    MountedBinding,
    IntoView,
    LayoutConstraint,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TurnPhase {
    #[default]
    ActionSnapshot,
    IntoView,
    FinalSettle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub value: DemandValue,
    pub changed_at: Revision,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DemandCounters {
    pub bodies_executed: u64,
    pub dormant_bodies_executed: u64,
    pub frontier_marks: u64,
    pub early_cutoffs: u64,
    pub guard_rechecks: u64,
    pub retired_edges: u64,
    pub notifications: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Read {
    id: CellId,
    sample: Sample,
}
type Reads = [Option<Read>; 2];
#[derive(Clone, Copy)]
struct Memo {
    sample: Sample,
    reads: Reads,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CellState {
    source: Option<DemandValue>,
    committed: Option<Memo>,
    roots: [u32; 5],
    links: edges::Links,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemandChange {
    pub cell: CellId,
    pub kind: RootKind,
    pub count: u32,
    pub sample: Sample,
}

struct Cell {
    expr: Option<Expr>,
    output: Option<SlotId>,
    state: CellState,
    // Issued marks index scratch only during their own turn or revision.
    visiting: (DedupStamp, u64),
    journal_mark: TouchStamp,
    source_mark: DedupStamp,
    mount_mark: DedupStamp,
    candidate: Option<(DedupStamp, usize)>,
    frontier: Revision,
    live: Option<(Revision, bool)>,
    #[cfg(debug_assertions)]
    bodies: u64,
}

#[derive(Default)]
pub(crate) struct DemandGraph {
    cells: Vec<Cell>,
    #[cfg(debug_assertions)]
    counters: DemandCounters,
    changes: Vec<DemandChange>,
}

fn push<T>(v: &mut Vec<T>, item: T) -> Result<(), CoreFault> {
    v.try_reserve(1)?;
    v.push(item);
    Ok(())
}

impl DemandGraph {
    fn define(
        &mut self,
        expr: Option<Expr>,
        source: Option<Sample>,
        output: Option<SlotId>,
    ) -> Result<CellId, CoreFault> {
        let id = CellId(self.cells.len());
        push(
            &mut self.cells,
            Cell {
                expr,
                output,
                state: CellState {
                    source: source.map(|s| s.value),
                    committed: source.map(|sample| Memo {
                        sample,
                        reads: [None; 2],
                    }),
                    ..Default::default()
                },
                visiting: Default::default(),
                journal_mark: TouchStamp::default(),
                source_mark: DedupStamp(0),
                mount_mark: DedupStamp(0),
                candidate: None,
                frontier: Revision(0),
                live: None,
                #[cfg(debug_assertions)]
                bodies: 0,
            },
        )?;
        Ok(id)
    }

    fn get(&self, id: CellId) -> Result<&Cell, CoreFault> {
        self.cells.get(id.0).ok_or(CoreFault::OutOfBounds)
    }

    fn edit(&mut self, id: CellId, journal: &mut TxnJournal) -> Result<&mut CellState, CoreFault> {
        let cell = self.cells.get_mut(id.0).ok_or(CoreFault::OutOfBounds)?;
        if cell.journal_mark != journal.stamp() {
            journal.before_cell(id, cell.state, cell.journal_mark)?;
            cell.journal_mark = journal.stamp();
        }
        Ok(&mut cell.state)
    }

    pub(crate) fn restore(
        &mut self,
        id: CellId,
        state: CellState,
        previous: TouchStamp,
    ) -> Result<(), CoreFault> {
        let cell = self.cells.get_mut(id.0).ok_or(CoreFault::OutOfBounds)?;
        cell.state = state;
        cell.journal_mark = previous;
        Ok(())
    }
}

struct Candidate {
    id: CellId,
    verified: Revision,
    memo: Option<Memo>,
    trace: [Option<CellId>; 2],
    active: bool,
    scoped: [u32; 2],
}

#[derive(Default)]
struct WriteOverlay(Vec<(CellId, DemandValue)>);

#[derive(Default)]
pub(crate) struct DemandTurn {
    pub(crate) phase: TurnPhase,
    revision: Revision,
    traversal: u64,
    stamp: DedupStamp,
    overlay: WriteOverlay,
    candidates: Vec<Candidate>,
    scoped: Vec<(CellId, RootKind)>,
    new_roots: Vec<CellId>,
    released: Vec<CellId>,
    sources: Vec<CellId>,
    frontier: Vec<CellId>,
    changes: Vec<DemandChange>,
}

impl DemandTurn {
    pub(crate) fn new(revision: Revision, stamp: DedupStamp) -> Self {
        Self {
            revision,
            stamp,
            ..Default::default()
        }
    }
    fn index(&mut self, graph: &mut DemandGraph, id: CellId) -> Result<usize, CoreFault> {
        let cell = graph.cells.get_mut(id.0).ok_or(CoreFault::OutOfBounds)?;
        if let Some((stamp, index)) = cell.candidate {
            if stamp == self.stamp {
                return Ok(index);
            }
        }
        let index = self.candidates.len();
        push(
            &mut self.candidates,
            Candidate {
                id,
                verified: Revision(0),
                memo: cell.state.committed,
                trace: [None; 2],
                active: false,
                scoped: [0; 2],
            },
        )?;
        cell.candidate = Some((self.stamp, index));
        Ok(index)
    }

    fn sample(&self, value: DemandValue, committed: Option<Memo>) -> Sample {
        // An intermediate observation certifies only this candidate revision.
        let prior =
            committed.filter(|m| self.phase != TurnPhase::IntoView && m.sample.value == value);
        Sample {
            value,
            changed_at: prior.map_or(self.revision, |m| m.sample.changed_at),
        }
    }

    fn pull(
        &mut self,
        graph: &mut DemandGraph,
        id: CellId,
        depth: usize,
        #[cfg(debug_assertions)] demanded: bool,
    ) -> Result<Sample, CoreFault> {
        let cell = graph.get(id)?;
        let Some(expr) = cell.expr else {
            let value = cell.state.source.ok_or(CoreFault::TypeMismatch)?;
            return Ok(self.sample(value, cell.state.committed));
        };
        let committed = cell.state.committed;
        let i = self.index(graph, id)?;
        let candidate = &self.candidates[i];
        if candidate.active {
            return Err(CoreFault::CycleDetected);
        }
        if candidate.verified == self.revision {
            return Ok(candidate.memo.ok_or(CoreFault::InvalidPlan)?.sample);
        }
        if depth >= crate::vm::VmBudget::default().depth {
            return Err(CoreFault::DepthBudgetExceeded);
        }
        let previous = candidate.memo;
        self.candidates[i].active = true;
        let result = (|| {
            self.candidates[i].trace = [None; 2];
            let mut reads = [None; 2];
            let mut valid = previous.is_some();
            if let Some(memo) = previous {
                for (port, old) in memo.reads.iter().flatten().enumerate() {
                    #[cfg(debug_assertions)]
                    if port == 0 && expr.guarded() {
                        graph.counters.guard_rechecks += 1;
                    }
                    self.candidates[i].trace[port] = Some(old.id);
                    let sample = self.pull(
                        graph,
                        old.id,
                        depth + 1,
                        #[cfg(debug_assertions)]
                        demanded,
                    )?;
                    reads[port] = Some(Read { id: old.id, sample });
                    if sample.value != old.sample.value {
                        valid = false;
                        break;
                    }
                }
            }
            let value = if let Some(memo) = previous.filter(|_| valid) {
                memo.sample.value
            } else {
                #[cfg(debug_assertions)]
                {
                    graph.cells[id.0].bodies += 1;
                    graph.counters.bodies_executed += 1;
                    if !demanded {
                        graph.counters.dormant_bodies_executed += 1;
                    }
                }
                let prefix = reads;
                reads = [None; 2];
                self.candidates[i].trace = [None; 2];
                let mut port = 0;
                expr.eval(|input| {
                    self.candidates[i].trace[port] = Some(input);
                    let sample = match prefix[port].filter(|r| r.id == input) {
                        Some(r) => r.sample,
                        None => self.pull(
                            graph,
                            input,
                            depth + 1,
                            #[cfg(debug_assertions)]
                            demanded,
                        )?,
                    };
                    reads[port] = Some(Read { id: input, sample });
                    port += 1;
                    Ok(sample.value)
                })?
            };
            let sample = self.sample(value, committed);
            let candidate = &mut self.candidates[i];
            candidate.verified = self.revision;
            candidate.memo = Some(Memo { sample, reads });
            Ok(sample)
        })();
        self.candidates[i].active = false;
        result
    }
}

#[cfg(test)]
use crate as engine;
#[cfg(test)]
#[path = "../tests/demand_phases/seeds.rs"]
mod seeds;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(not(debug_assertions), target_pointer_width = "64"))]
    #[test]
    fn release_cell_omits_body_counter_storage() {
        let size = core::mem::size_of::<Cell>();
        assert!(size <= 416, "demand cell: {size} > 416 bytes");
    }

    #[test]
    fn failed_pull_is_retryable_with_the_original_cause() {
        let mut s = crate::CoreSession::new(1);
        let id = s.derive(Expr::Read(CellId(300))).unwrap();
        let mut turn = DemandTurn::new(Revision(1), DedupStamp(1));
        for _ in 0..2 {
            assert_eq!(
                turn.pull(
                    &mut s.demand,
                    id,
                    0,
                    #[cfg(debug_assertions)]
                    true
                ),
                Err(CoreFault::OutOfBounds)
            );
        }
    }

    #[test]
    fn observer_refuses_rewound_revision() {
        assert!(seeds::clock_history(|_, _| {}));
        assert!(!seeds::clock_history(|s, old| s
            .protocol
            .rewind_revision(old)));
    }

    #[test]
    fn observer_refuses_net_equal_stamp_inflation() {
        assert!(seeds::net_equal(|_, _| {}));
        assert!(!seeds::net_equal(|s, id| {
            let inflated = s.clocks().0;
            s.demand.cells[id.0]
                .state
                .committed
                .as_mut()
                .unwrap()
                .sample
                .changed_at = inflated;
        }));
    }
}
