#![allow(dead_code, unused_imports)]
//! Layout solver facade over `exact-layout*` (`exact-layout-block`, `exact-layout-flex`,
//! `exact-layout-grid`, `exact-layout-columns`).

mod convert;
mod incremental;
pub mod style_types;
pub mod tree;
pub mod types;

pub use style_types::{
    compute_leaf_layout, AlignContent, AlignItems, AlignSelf, AvailableSpace, Baselines, BoxSizing,
    CollapsibleMarginSet, Direction, Display, FlexDirection, FlexWrap, GridAutoFlow,
    JustifyContent, JustifyItems, JustifySelf, Layout, LayoutInput, LayoutOutput, MaybeMath,
    MaybeResolve, Multicol, Overflow, Position, Rare, RareStyle, RequestedAxis, ResolveOrZero,
    RunMode, SizingMode, Style,
};
pub use tree::{SizeCacheCounts, SizeCachePolicy, TaffyTree, TraversePartialTree};
pub use types::{
    CompactLength, Dimension, ExpandedLengthPercentageAuto, ExpandedMaxTrackSizingFunction,
    ExpandedMinTrackSizingFunction, GridPlacement, GridTemplateComponent, GridTemplateRepetition,
    LengthPercentage, LengthPercentageAuto, Line, MaxTrackSizingFunction, MinTrackSizingFunction,
    NodeId, Point, Rect, RepetitionCount, Size, TaffyError, TaffyMaxContent, TaffyMinContent,
    TaffyZero, TrackSizingFunction,
};

pub mod geometry {
    pub use super::types::{Line, Point, Rect, Size};
}

pub mod style {
    pub use super::style_types::{
        AlignContent, AlignItems, AlignSelf, AvailableSpace, BoxSizing, Direction, Display,
        FlexDirection, FlexWrap, GridAutoFlow, JustifyContent, JustifyItems, JustifySelf, Multicol,
        Overflow, Position, Rare, RareStyle, Style,
    };
    pub use super::types::{
        CompactLength, Dimension, ExpandedLengthPercentageAuto, ExpandedMaxTrackSizingFunction,
        ExpandedMinTrackSizingFunction, GridPlacement, GridTemplateComponent,
        GridTemplateRepetition, LengthPercentage, LengthPercentageAuto, MaxTrackSizingFunction,
        MinTrackSizingFunction, RepetitionCount, TrackSizingFunction,
    };
}

pub mod style_helpers {
    pub use super::types::{
        auto, fit_content, fr, length, line, max_content, min_content, minmax, percent, span, zero,
        TaffyAuto, TaffyFitContent, TaffyMaxContent, TaffyMinContent, TaffyZero,
    };
}

pub mod util {
    pub use super::style_types::{MaybeMath, MaybeResolve, ResolveOrZero};
}

pub mod prelude {
    pub use super::style_helpers::{
        auto, fit_content, fr, length, line, max_content, min_content, minmax, percent, span, zero,
    };
    pub use super::style_types::{
        AlignContent, AlignItems, AlignSelf, AvailableSpace, Display, FlexDirection, FlexWrap,
        JustifyContent, JustifyItems, JustifySelf, Layout, Overflow, Position, Style,
    };
    pub use super::tree::{TaffyTree, TraversePartialTree};
    pub use super::types::{
        Dimension, GridPlacement, GridTemplateComponent, LengthPercentage, LengthPercentageAuto,
        Line, NodeId, Point, Rect, Size, TaffyMaxContent, TaffyMinContent, TaffyZero,
    };
}
