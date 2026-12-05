//! Opt-in DOM identity, ordered maps, typed props, and form control value helpers
//! extracted from `kernel/src/` (LLP 1210.000 D1).
//!
//! Gated behind the `dom` feature so `--no-default-features` and `default`
//! keep zero runtime dependencies for `#![no_std]` `hello` (P9).

pub mod control;
pub mod id;
pub mod props;
pub mod sorted;

pub use control::{is_option_node, option_label, Progress, Range, RoleStep, RoleStop};
pub use id::{AxisOffer, Frame, IdHasher, IdMap, IdSet, NodeFlags, NodeKey, Offer, ViewId};
pub use props::{PropList, PropValue};
pub use sorted::{SlotSet, SortedMap, SortedSet};
