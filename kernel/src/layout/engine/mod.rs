//! Internal layout engine bridge backed by `exact-layout` (`layout/api`,
//! `layout/block`, `layout/flex`, `layout/grid`, `layout/columns`).
//!
//! Backs `exact-kernel`'s arena, transaction, cover/block/table/button/field,
//! and publication layers directly on Exact's own layout engine.
#![allow(dead_code, missing_docs, unused_imports, clippy::all)]

mod frames;
pub mod geometry;
mod leaf;
mod lower;
mod overflow;
mod run;
pub mod style;
pub mod tree;

pub use geometry::{Line, Point, Rect, Size};
pub use leaf::compute_leaf_layout;
pub use style::{
    AlignContent, AlignItems, AlignSelf, AvailableSpace, BoxSizing, CompactLength, Dimension,
    Direction, Display, ExpandedDimension, ExpandedLengthPercentage, ExpandedLengthPercentageAuto,
    ExpandedMaxTrackSizingFunction, ExpandedMinTrackSizingFunction, FlexDirection, FlexWrap,
    GridAutoFlow, GridPlacement, GridTemplateComponent, GridTemplateRepetition, JustifyContent,
    JustifyItems, JustifySelf, LengthPercentage, LengthPercentageAuto, MaxTrackSizingFunction,
    MinTrackSizingFunction, Multicol, Overflow, Position, Rare, RareStyle, RepetitionCount, Style,
    TrackSizingFunction,
};
pub use tree::{
    Baselines, Layout, LayoutError as TaffyError, LayoutInput, LayoutOutput, NodeId, RequestedAxis,
    RunMode, SizeCacheCounts, SizeCachePolicy, SizingMode, TraversePartialTree, Tree as TaffyTree,
};

pub mod prelude {
    pub use super::geometry::{Line, Point, Rect, Size};
    pub use super::style::{
        auto, fit_content, fr, length, line, max_content, min_content, minmax, percent, span, zero,
        AlignContent, AlignItems, AlignSelf, AvailableSpace, BoxSizing, Dimension, Display,
        FlexDirection, FlexWrap, GridAutoFlow, GridPlacement, GridTemplateComponent,
        JustifyContent, JustifyItems, JustifySelf, LengthPercentage, LengthPercentageAuto,
        Position, Style, TaffyMaxContent,
    };
    pub use super::tree::{Layout, NodeId, Tree as TaffyTree};
}

pub mod style_helpers {
    pub use super::style::{
        auto, fit_content, fr, length, line, max_content, min_content, minmax, percent, span, zero,
        TaffyMaxContent,
    };
}

pub mod util {
    pub use super::geometry::{MaybeResolve, ResolveOrZero};
}
