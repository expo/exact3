//! What a commit staged over several phases asks of the transaction before it copies
//! what it would be undone from (`Kernel::begin_document_commit`).
use super::{validate, ApplyError, NodeArena, Op};

/// Whether `continue_document` would write `ops`: its validation alone, for a caller
/// that prepares something between the check and the first write.
pub(crate) fn validated(arena: &NodeArena, ops: &[Op]) -> Result<(), ApplyError> {
    validate(
        arena,
        ops,
        #[cfg(exact_native)]
        None,
    )
    .map(|_| ())
}
