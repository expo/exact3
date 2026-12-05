//! Scroll and view timelines (pure grammar re-exported from `exact-style-api`; lookup/place stay in kernel).
pub use exact_style_api::css::timeline::*;
mod lookup;
mod place;
pub use lookup::Found;
pub(crate) use lookup::{refresh, rows, Registry};
pub use place::{TimelineBinding, TimelineScroller};

static LINKED_KERNEL: std::sync::OnceLock<(lookup::Resolve, place::Place)> =
    std::sync::OnceLock::new();

/// Link the rows' grammar, the name lookup and the placement into this artifact.
pub fn link() {
    exact_style_api::css::timeline::link();
    let _ = LINKED_KERNEL.set((lookup::resolve, place::place));
}

pub(crate) fn linked_resolve() -> Option<lookup::Resolve> {
    LINKED_KERNEL.get().map(|x| x.0)
}

pub(crate) fn linked_place() -> Option<place::Place> {
    LINKED_KERNEL.get().map(|x| x.1)
}
