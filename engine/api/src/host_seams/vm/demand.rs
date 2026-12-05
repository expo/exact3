//! Read metadata exists only on the demand evaluator's path.
use super::{Env, Read};
use std::cell::RefCell;

pub(super) trait ReadLog: Default {
    const ENABLED: bool;
    fn note(&self, read: Read, env: &Env<'_>);
    fn extend(&self, reads: Vec<Read>);
    fn finish(self) -> Vec<Read>;
}
impl ReadLog for () {
    const ENABLED: bool = false;
    #[inline]
    fn note(&self, _: Read, _: &Env<'_>) {}
    #[inline]
    fn extend(&self, _: Vec<Read>) {}
    #[inline]
    fn finish(self) -> Vec<Read> {
        Vec::new()
    }
}
impl ReadLog for RefCell<Vec<Read>> {
    const ENABLED: bool = true;
    fn note(&self, read: Read, env: &Env<'_>) {
        self.borrow_mut().push(read);
        env.demand
            .expect("demand evaluation has its observer")
            .read(read, env);
    }
    fn extend(&self, reads: Vec<Read>) {
        self.borrow_mut().extend(reads);
    }
    fn finish(self) -> Vec<Read> {
        self.into_inner()
    }
}
