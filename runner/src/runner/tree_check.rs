//! A host's check of the tree a commit makes, read before the kernel keeps the commit. A plan
//! with no list commits in one phase, and its batch is checked as the tree it proposes,
//! before the kernel writes any of it, so a refusal has nothing to put back and such a
//! product links no staged commit (LLP 1172 P9). A plan with a list stages a batch the check
//! asks of, and the check reads the staged tree after its last write and before it
//! finishes, the point after which a commit stands; a refusal aborts it, so the turn record
//! undoes the runner's tree, its nodes and the state its arms own as they were.
use super::{DataSource, Runner, RunnerError};
use exact_kernel::{Kernel, KernelError, Op};

/// What a host refuses of a tree, and which batches can change its answer.
#[derive(Clone, Copy, Debug)]
pub struct TreeCheck {
    /// Whether applying `ops` to the kernel as it stands can change what `check` answers.
    pub asks: fn(&Kernel, &[Op]) -> bool,
    /// The refusal of the tree the batch `ops` makes: the kernel's tree with `pending`
    /// applied, read before they are written. `pending` is `ops` before a one-phase commit,
    /// and empty inside a staged commit that has written them.
    pub check: fn(&Kernel, pending: &[Op], ops: &[Op]) -> Result<(), KernelError>,
}

impl<D: DataSource> Runner<D> {
    /// Check every later commit's tree with `check`, or none.
    pub fn set_tree_check(&mut self, check: Option<TreeCheck>) {
        self.tree_check = check;
    }

    /// The check a batch of `ops` asks, if any.
    pub(super) fn tree_check_for(&self, ops: &[Op]) -> Option<TreeCheck> {
        self.tree_check.filter(|c| (c.asks)(&self.kernel, ops))
    }

    /// The host's refusal of the tree `ops` make, with `pending` of them not yet written.
    pub(super) fn check_tree(
        &self,
        check: Option<TreeCheck>,
        pending: &[Op],
        ops: &[Op],
    ) -> Result<(), RunnerError> {
        check.map_or(Ok(()), |c| {
            (c.check)(&self.kernel, pending, ops).map_err(RunnerError::from)
        })
    }
}
