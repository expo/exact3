//! Apple input exports share one captured runner (LLP 1172.006 E8, E12).
//! The build selects the clock and shown-input entries from the plan.
pub mod captured;
use captured::ArchiveRegistry;
pub mod entries;
#[cfg(all(test, not(feature = "shown-archive")))]
mod tests;
#[path = "../transport/carrier.rs"]
pub mod transport;
