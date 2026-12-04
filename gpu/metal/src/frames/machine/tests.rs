//! The machine's instruments: the walk of every order of its events, the
//! contract's second statement the walk compares it with, the faults the walk
//! refuses, the rules at a display's own numbers, and what the glue's checks
//! on a real display link read of the machine.
mod model;
mod numbers;
#[cfg(all(any(target_os = "macos", target_env = "sim"), debug_assertions))]
pub(super) mod probe;
mod seeds;
mod walk;
