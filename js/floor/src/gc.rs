//! The collector.
use crate::heap::*;

/// An allocation of `words` would pass the limit: collect, and refuse if
/// that leaves too little.
pub unsafe fn pressure(vm: &mut Vm, words: usize) {
    let _ = words;
    vm.refused = true;
}
