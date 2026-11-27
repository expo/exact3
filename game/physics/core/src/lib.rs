//! Shared saved schemas and deterministic solver arithmetic (LLP 1188).
#![forbid(unsafe_code)]

#[cfg(test)]
#[path = "../tests/unit/arithmetic.rs"]
mod arithmetic_tests;

mod admission;
#[doc(hidden)]
pub mod boundary;
pub mod math;
mod registration;
mod state;
mod types;

pub use admission::*;
pub use exact_game_collide::{Contact, Contacts, Phase};
pub use exact_game_core::Registration;
pub use math::*;
pub use registration::{register_2d, register_3d};
pub use state::*;
pub use types::*;

/// Logical work performed by one session since its counters were reset.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Work {
    pub active_gathers: u64,
    pub constraint_rows: u64,
    pub written_rows: u64,
    pub published_events: u64,
}

#[derive(Default)]
pub struct WorkCell(#[cfg(debug_assertions)] core::cell::Cell<Work>);

impl WorkCell {
    #[inline]
    pub fn bump(&self, _update: impl FnOnce(&mut Work)) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.0.get();
            _update(&mut work);
            self.0.set(work);
        }
    }

    pub fn take(&self) -> Work {
        #[cfg(debug_assertions)]
        return self.0.take();
        #[cfg(not(debug_assertions))]
        Work::default()
    }
}
