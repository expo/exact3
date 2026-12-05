//! Layout-free web DOM arena and Plan evaluator (LLP 1210.004 D4).
//!
//! Replaces `exact-kernel` + `exact-runner` in `web/`, `web/tests/routes/`,
//! `host/web/`, and `host/web-js/` without pulling Taffy or layout into the
//! web crates. Strictly behind the `host-seams` Cargo feature (P9).

pub mod dom;
pub mod engine;
pub mod eval;
pub mod events;
pub mod queries;
pub mod scene_dom;
pub mod timed;

pub use dom::{Choice, WebDom, WebNodeRef, WebOp};
pub use engine::{checked_router, Declared, Links, WebCapability, WebEngine};
pub use eval::{Carried, Checkpoint, WebCollection, WebCollectionRow, WebRunner};
pub use events::{Advanced, ControlValue, WebCommand, WebError, WebEvent, TIMER_FIRE_LIMIT};
pub use scene_dom::DomOp;
pub use timed::CollectionHandle;
