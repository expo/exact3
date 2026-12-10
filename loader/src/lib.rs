//! Hostless request coordination (LLP 1172.000 E3, E7, E12, E15, E16).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
extern crate core as rust_core;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
use exact_engine_api::{CapabilityInfo, Engine, Reply, Verdict, Work};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;
mod cache;
mod core;
pub mod faults;
mod loaded;
pub use cache::DEFAULT_CACHE_BYTES;
pub use core::Exchange;
pub use loaded::Loaded;
/// Milliseconds on a monotonic clock supplied by the caller.
pub type Time = u64;
pub type Request = Work<()>;
/// Hosts post completions back to `Loader::complete`, never to the engine.
pub trait Transport {
    fn start(&mut self, exchange: Exchange, request: &Request);
    fn abort(&mut self, exchange: &Exchange);
}
/// One session's store and capability book; it owns no clock or executor.
pub struct Loader<C> {
    state: core::State<C>,
}
impl<C> Loader<C> {
    pub fn new(body_ceiling: usize) -> Self {
        Self {
            state: core::State::new(body_ceiling),
        }
    }
    /// Construct a loader with an explicit in-memory HTTP cache byte cap (`LLP 1240.001` D2).
    pub fn with_cache_ceiling(body_ceiling: usize, cache_bytes: usize) -> Self {
        Self {
            state: core::State::with_cache_ceiling(body_ceiling, cache_bytes),
        }
    }
    /// Queue an answer, or refuse an unknown, cancelled or consumed exchange.
    /// Oversized bodies become `body-ceiling` failures; successful mutations still invalidate.
    pub fn complete(&mut self, exchange: &Exchange, reply: Reply, now: Time) -> Verdict {
        self.state.complete(exchange, reply, now)
    }
    /// Stop carrying pending exchanges. Drop has the same failure semantics.
    pub fn close(&mut self) {
        self.state.close();
    }
}
impl<C: Clone + rust_core::fmt::Debug> Loader<C> {
    /// Drain cancellations, offer held replies before newly ready answers, then release work.
    /// This is the loader's only call path to `Engine::deliver`.
    /// While the engine holds completions, ready replies stay here and report `Suspended`.
    /// Storage follows the server's answer, regardless of the door's verdict:
    /// complete cacheable responses are stored and successful unsafe responses invalidate.
    /// A held answer updates storage when it is first held, once.
    /// An answer served from storage is never written back to it.
    pub fn pump<E: Engine<Capability = C>, T: Transport>(
        &mut self,
        engine: &mut E,
        transport: &mut T,
        now: Time,
    ) -> Vec<(Exchange, Verdict)> {
        self.state.pump(engine, transport, now)
    }
}
impl<C> Drop for Loader<C> {
    fn drop(&mut self) {
        self.close();
    }
}
#[cfg(test)]
mod cases_tests;
pub mod exls;
pub mod launch;
#[cfg(test)]
mod rfc1240_tests;
#[cfg(test)]
mod sim_tests;
#[cfg(test)]
mod tests;
