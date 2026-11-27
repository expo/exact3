use exact_layout::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FlowAxis {
    #[default]
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Packing {
    #[default]
    Sparse,
    Dense,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AutoFlow {
    pub axis: FlowAxis,
    pub packing: Packing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPlacement {
    /// Track index relative to the explicit grid. Negative indices precede it.
    pub start: Option<i32>,
    pub span: u32,
}

impl Default for GridPlacement {
    fn default() -> Self {
        Self {
            start: None,
            span: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridItemStyle {
    /// Inline and block placement, in that order.
    pub placement: [GridPlacement; 2],
    pub justify_self: AlignSelf,
    /// Used to preserve the intrinsic dimensions of replaced items.
    pub replaced: bool,
}

#[derive(Clone, Debug, Default)]
pub enum TrackSize {
    #[default]
    Auto,
    MinContent,
    MaxContent,
    Px(f32),
    /// A fraction of the relevant content-box size.
    Percent(f32),
    Flex(f32),
    MinMax(Box<(TrackSize, TrackSize)>),
    FitContent(LengthValue),
}

#[derive(Clone, Default)]
pub struct GridOptions {
    /// Optional track lists override the shared style's explicit columns and rows.
    pub tracks: [Option<Vec<TrackSize>>; 2],
    pub auto_tracks: [TrackSize; 2],
    pub auto_flow: AutoFlow,
    pub justify_items: AlignItems,
    pub items: BTreeMap<NodeKey, GridItemStyle>,
}

pub(crate) fn reads_basis(value: LengthValue, calc: &CalcTable) -> bool {
    match value {
        LengthValue::Percent(_) => true,
        LengthValue::Calc(id) => calc.get(id).fraction != 0.,
        _ => false,
    }
}

pub(crate) fn as_self(value: AlignItems) -> AlignSelf {
    match value {
        AlignItems::Normal => AlignSelf::Normal,
        AlignItems::Stretch => AlignSelf::Stretch,
        AlignItems::Start | AlignItems::FlexStart => AlignSelf::Start,
        AlignItems::End | AlignItems::FlexEnd => AlignSelf::End,
        AlignItems::Center => AlignSelf::Center,
        AlignItems::Baseline => AlignSelf::Baseline,
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ContentAlign {
    Start,
    End,
    Center,
    Between,
    Around,
    Evenly,
    Stretch,
}

impl From<JustifyContent> for ContentAlign {
    fn from(v: JustifyContent) -> Self {
        match v {
            JustifyContent::Normal | JustifyContent::Stretch => Self::Stretch,
            JustifyContent::Start | JustifyContent::FlexStart => Self::Start,
            JustifyContent::End | JustifyContent::FlexEnd => Self::End,
            JustifyContent::Center => Self::Center,
            JustifyContent::SpaceBetween => Self::Between,
            JustifyContent::SpaceAround => Self::Around,
            JustifyContent::SpaceEvenly => Self::Evenly,
        }
    }
}

impl From<AlignContent> for ContentAlign {
    fn from(v: AlignContent) -> Self {
        match v {
            AlignContent::Normal | AlignContent::Stretch => Self::Stretch,
            AlignContent::Start | AlignContent::FlexStart | AlignContent::Baseline => Self::Start,
            AlignContent::End | AlignContent::FlexEnd => Self::End,
            AlignContent::Center => Self::Center,
            AlignContent::SpaceBetween => Self::Between,
            AlignContent::SpaceAround => Self::Around,
            AlignContent::SpaceEvenly => Self::Evenly,
        }
    }
}
