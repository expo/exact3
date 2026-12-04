//! The reply matrix's carrier, fixtures and schedules, as the host comparison runs them
//! (`engine/core-engine/tests/comparison/replies.rs`), and the turn driver beside them.
use super::*;
use std::collections::BTreeSet;

include!("../../../core-engine/tests/comparison/replies/carrier.rs");
include!("../../../core-engine/tests/comparison/replies/schedules.rs");

mod plans {
    use super::*;
    include!("../../../core-engine/tests/comparison/replies/fixtures.rs");
}
mod requests {
    use super::*;
    include!("../../../core-engine/tests/comparison/replies/requests/authored.rs");
}
mod strict {
    use super::*;
    include!("../../../core-engine/tests/comparison/replies/strict_schedules.rs");
}
#[path = "../../../core-engine/tests/comparison/replies/named.rs"]
pub(super) mod named;
#[path = "../../../core-engine/tests/comparison/replies/summed.rs"]
mod summed;

#[path = "seeds.rs"]
pub(super) mod seeds;
#[path = "turns.rs"]
pub(super) mod turns;
