//! Animation timelines: value types and CSS grammars re-exported from
//! `exact-kernel-style`, plus kernel tree lookup (`lookup`) and layout
//! placement (`place`).

pub use exact_kernel_style::timeline::{
    reads_x, AnimationRange, AnimationTimeline, Anonymous, Axis, DragTimeline, NamedTimeline,
    Offset, RangeEdge, RangeName, Scroller, TimelineName, TimelineScope, ViewTimelineInset,
    CLOCK_FUNCTION,
};

mod lookup;
mod place;
pub use lookup::Found;
pub(crate) use lookup::{refresh, rows, Registry};
pub use place::{TimelineBinding, TimelineScroller};

/// The linked lookup and placement hooks, once [`link`] is called.
pub(super) static LINKED: std::sync::OnceLock<Hooks> = std::sync::OnceLock::new();

pub(super) struct Hooks {
    pub(super) resolve: lookup::Resolve,
    pub(super) place: place::Place,
}

/// Link the rows' grammar, the name lookup and the placement into this
/// artifact.
pub fn link() {
    exact_kernel_style::timeline::link();
    let _ = LINKED.set(Hooks {
        resolve: lookup::resolve,
        place: place::place,
    });
}
