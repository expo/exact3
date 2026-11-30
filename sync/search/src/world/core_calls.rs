use std::{cell::Cell, rc::Rc};

use exact_sync_api::CoreCalls;

/// A synchronous observation belongs to the search. Only the difference across
/// a single owner call is evidence, so forks may use the same counter.
#[derive(Clone, Default)]
pub(crate) struct CountCalls(Rc<Cell<u64>>);

impl CountCalls {
    pub(super) fn count(&self) -> u64 {
        self.0.get()
    }
}

impl CoreCalls for CountCalls {
    fn run<T>(&self, call: impl FnOnce() -> T) -> T {
        self.0.set(self.count() + 1);
        call()
    }
}
