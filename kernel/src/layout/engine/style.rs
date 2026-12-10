//! Layout style types lowered into `exact-layout::BoxStyle`.
use super::geometry::{Line, MaybeResolve, Point, Rect, ResolveOrZero, Size};
use core::ops::{Deref, DerefMut};
use std::sync::Arc;

/// Safe tagged 64-bit length representation (zero unsafe code).
/// Packs tag in low 8 bits and f32 bits in upper 32 bits, or calc handle id << 3
/// with low 3 bits = 0 (`CALC_TAG`).
#[derive(Copy, Clone, Debug)]
pub struct CompactLength(u64);

impl PartialEq for CompactLength {
    fn eq(&self, other: &Self) -> bool {
        if self.is_calc() || other.is_calc() {
            return self.0 == other.0;
        }
        let t1 = self.tag();
        let t2 = other.tag();
        if t1 != t2 {
            return false;
        }
        match t1 {
            Self::AUTO_TAG | Self::MIN_CONTENT_TAG | Self::MAX_CONTENT_TAG => true,
            _ => self.value() == other.value(),
        }
    }
}

impl CompactLength {
    pub const CALC_TAG: u8 = 0;
    pub const LENGTH_TAG: u8 = 1;
    pub const PERCENT_TAG: u8 = 2;
    pub const AUTO_TAG: u8 = 3;
    pub const MIN_CONTENT_TAG: u8 = 4;
    pub const MAX_CONTENT_TAG: u8 = 5;
    pub const FIT_CONTENT_PX_TAG: u8 = 6;
    pub const FIT_CONTENT_PERCENT_TAG: u8 = 7;
    pub const FR_TAG: u8 = 9;

    pub const ZERO: Self = Self::length(0.0);
    pub const AUTO: Self = Self::from_tag(Self::AUTO_TAG);
    pub const MIN_CONTENT: Self = Self::from_tag(Self::MIN_CONTENT_TAG);
    pub const MAX_CONTENT: Self = Self::from_tag(Self::MAX_CONTENT_TAG);
    pub const FIT_CONTENT_PX_TAG_ONLY: Self = Self::from_tag(Self::FIT_CONTENT_PX_TAG);

    pub const fn from_tag(tag: u8) -> Self {
        Self(tag as u64)
    }

    pub const fn length(value: f32) -> Self {
        Self(((value.to_bits() as u64) << 32) | (Self::LENGTH_TAG as u64))
    }

    pub const fn percent(value: f32) -> Self {
        Self(((value.to_bits() as u64) << 32) | (Self::PERCENT_TAG as u64))
    }

    pub const fn fr(value: f32) -> Self {
        Self(((value.to_bits() as u64) << 32) | (Self::FR_TAG as u64))
    }

    pub const fn fit_content_px(value: f32) -> Self {
        Self(((value.to_bits() as u64) << 32) | (Self::FIT_CONTENT_PX_TAG as u64))
    }

    pub const fn fit_content_percent(value: f32) -> Self {
        Self(((value.to_bits() as u64) << 32) | (Self::FIT_CONTENT_PERCENT_TAG as u64))
    }

    pub fn calc(ptr: *const ()) -> Self {
        // Handles from `kernel/src/style/handles.rs` are `(id << 3) as *const ()`
        // so low 3 bits are 0.
        Self(ptr as usize as u64)
    }

    pub const fn tag(self) -> u8 {
        if self.is_calc() {
            Self::CALC_TAG
        } else {
            (self.0 & 0xff) as u8
        }
    }

    pub const fn value(self) -> f32 {
        f32::from_bits((self.0 >> 32) as u32)
    }

    pub const fn is_calc(self) -> bool {
        (self.0 & 0b111) == 0 && self.0 != 0
    }

    pub const fn calc_value(self) -> *const () {
        self.0 as usize as *const ()
    }

    pub const fn is_auto(self) -> bool {
        self.0 == (Self::AUTO_TAG as u64)
    }

    pub const fn uses_percentage(self) -> bool {
        let t = self.tag();
        t == Self::PERCENT_TAG || t == Self::FIT_CONTENT_PERCENT_TAG || t == Self::CALC_TAG
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct LengthPercentage(pub(crate) CompactLength);

impl Default for LengthPercentage {
    fn default() -> Self {
        Self(CompactLength::ZERO)
    }
}

impl LengthPercentage {
    pub const ZERO: Self = Self(CompactLength::ZERO);

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }

    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }

    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }

    pub const fn into_raw(self) -> CompactLength {
        self.0
    }

    pub fn expand(self) -> ExpandedLengthPercentage {
        match self.0.tag() {
            CompactLength::LENGTH_TAG => ExpandedLengthPercentage::Length(self.0.value()),
            CompactLength::PERCENT_TAG => ExpandedLengthPercentage::Percent(self.0.value()),
            CompactLength::CALC_TAG => ExpandedLengthPercentage::Calc(self.0.calc_value()),
            _ => ExpandedLengthPercentage::Length(0.0),
        }
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ExpandedLengthPercentage {
    Length(f32),
    Percent(f32),
    Calc(*const ()),
}

impl MaybeResolve<Option<f32>, Option<f32>> for LengthPercentage {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        match self.expand() {
            ExpandedLengthPercentage::Length(v) => Some(v),
            ExpandedLengthPercentage::Percent(p) => context.map(|b| b * p),
            ExpandedLengthPercentage::Calc(ptr) => context.map(|b| calc_resolver(ptr, b)),
        }
    }
}

impl ResolveOrZero<Option<f32>, f32> for LengthPercentage {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> f32 {
        self.maybe_resolve(context, calc_resolver).unwrap_or(0.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct LengthPercentageAuto(pub(crate) CompactLength);

impl Default for LengthPercentageAuto {
    fn default() -> Self {
        Self(CompactLength::AUTO)
    }
}

impl LengthPercentageAuto {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::AUTO);

    pub const fn auto() -> Self {
        Self(CompactLength::AUTO)
    }

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }

    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }

    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }

    pub const fn is_auto(self) -> bool {
        self.0.is_auto()
    }

    pub const fn into_raw(self) -> CompactLength {
        self.0
    }

    pub fn expand(self) -> ExpandedLengthPercentageAuto {
        match self.0.tag() {
            CompactLength::AUTO_TAG => ExpandedLengthPercentageAuto::Auto,
            CompactLength::LENGTH_TAG => ExpandedLengthPercentageAuto::Length(self.0.value()),
            CompactLength::PERCENT_TAG => ExpandedLengthPercentageAuto::Percent(self.0.value()),
            CompactLength::CALC_TAG => ExpandedLengthPercentageAuto::Calc(self.0.calc_value()),
            _ => ExpandedLengthPercentageAuto::Auto,
        }
    }
}

impl From<LengthPercentage> for LengthPercentageAuto {
    fn from(v: LengthPercentage) -> Self {
        Self(v.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ExpandedLengthPercentageAuto {
    Auto,
    Length(f32),
    Percent(f32),
    Calc(*const ()),
}

impl MaybeResolve<Option<f32>, Option<f32>> for LengthPercentageAuto {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        match self.expand() {
            ExpandedLengthPercentageAuto::Auto => None,
            ExpandedLengthPercentageAuto::Length(v) => Some(v),
            ExpandedLengthPercentageAuto::Percent(p) => context.map(|b| b * p),
            ExpandedLengthPercentageAuto::Calc(ptr) => context.map(|b| calc_resolver(ptr, b)),
        }
    }
}

impl ResolveOrZero<Option<f32>, f32> for LengthPercentageAuto {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> f32 {
        self.maybe_resolve(context, calc_resolver).unwrap_or(0.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Dimension(pub(crate) CompactLength);

impl Default for Dimension {
    fn default() -> Self {
        Self(CompactLength::AUTO)
    }
}

impl Dimension {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::AUTO);

    pub const fn auto() -> Self {
        Self(CompactLength::AUTO)
    }

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }

    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }

    pub const fn min_content() -> Self {
        Self(CompactLength::MIN_CONTENT)
    }

    pub const fn max_content() -> Self {
        Self(CompactLength::MAX_CONTENT)
    }

    pub const fn fit_content() -> Self {
        Self(CompactLength::FIT_CONTENT_PX_TAG_ONLY)
    }

    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }

    pub const fn is_auto(self) -> bool {
        self.0.is_auto()
    }

    pub const fn into_raw(self) -> CompactLength {
        self.0
    }

    pub fn expand(self) -> ExpandedDimension {
        match self.0.tag() {
            CompactLength::AUTO_TAG => ExpandedDimension::Auto,
            CompactLength::LENGTH_TAG => ExpandedDimension::Length(self.0.value()),
            CompactLength::PERCENT_TAG => ExpandedDimension::Percent(self.0.value()),
            CompactLength::MIN_CONTENT_TAG => ExpandedDimension::MinContent,
            CompactLength::MAX_CONTENT_TAG => ExpandedDimension::MaxContent,
            CompactLength::CALC_TAG => ExpandedDimension::Calc(self.0.calc_value()),
            _ => ExpandedDimension::Auto,
        }
    }
}

impl From<LengthPercentage> for Dimension {
    fn from(v: LengthPercentage) -> Self {
        Self(v.0)
    }
}

impl From<LengthPercentageAuto> for Dimension {
    fn from(v: LengthPercentageAuto) -> Self {
        Self(v.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ExpandedDimension {
    Auto,
    Length(f32),
    Percent(f32),
    MinContent,
    MaxContent,
    Calc(*const ()),
}

impl MaybeResolve<Option<f32>, Option<f32>> for Dimension {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        match self.expand() {
            ExpandedDimension::Length(v) => Some(v),
            ExpandedDimension::Percent(p) => context.map(|b| b * p),
            ExpandedDimension::Calc(ptr) => context.map(|b| calc_resolver(ptr, b)),
            ExpandedDimension::Auto
            | ExpandedDimension::MinContent
            | ExpandedDimension::MaxContent => None,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum AvailableSpace {
    Definite(f32),
    MinContent,
    MaxContent,
}

impl AvailableSpace {
    pub fn into_option(self) -> Option<f32> {
        match self {
            Self::Definite(v) => Some(v),
            Self::MinContent | Self::MaxContent => None,
        }
    }
}

pub trait TaffyMaxContent {
    const MAX_CONTENT: Self;
}

impl TaffyMaxContent for AvailableSpace {
    const MAX_CONTENT: Self = AvailableSpace::MaxContent;
}

impl TaffyMaxContent for Size<AvailableSpace> {
    const MAX_CONTENT: Self = Size {
        width: AvailableSpace::MaxContent,
        height: AvailableSpace::MaxContent,
    };
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum Display {
    #[default]
    Block,
    Flex,
    Grid,
    None,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum BoxSizing {
    #[default]
    BorderBox,
    ContentBox,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum Overflow {
    #[default]
    Visible,
    Clip,
    Hidden,
    Scroll,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
    RowReverse,
    ColumnReverse,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum FlexWrap {
    #[default]
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum AlignmentSafety {
    Unsafe,
    Safe,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum AlignItemsKeyword {
    Start,
    End,
    FlexStart,
    FlexEnd,
    SelfStart,
    SelfEnd,
    Left,
    Right,
    Center,
    Baseline,
    Stretch,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub struct AlignItems {
    pub keyword: AlignItemsKeyword,
    pub safety: AlignmentSafety,
}

impl AlignItems {
    pub const START: Self = Self {
        keyword: AlignItemsKeyword::Start,
        safety: AlignmentSafety::Unsafe,
    };
    pub const END: Self = Self {
        keyword: AlignItemsKeyword::End,
        safety: AlignmentSafety::Unsafe,
    };
    pub const FLEX_START: Self = Self {
        keyword: AlignItemsKeyword::FlexStart,
        safety: AlignmentSafety::Unsafe,
    };
    pub const FLEX_END: Self = Self {
        keyword: AlignItemsKeyword::FlexEnd,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SELF_START: Self = Self {
        keyword: AlignItemsKeyword::SelfStart,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SELF_END: Self = Self {
        keyword: AlignItemsKeyword::SelfEnd,
        safety: AlignmentSafety::Unsafe,
    };
    pub const LEFT: Self = Self {
        keyword: AlignItemsKeyword::Left,
        safety: AlignmentSafety::Unsafe,
    };
    pub const RIGHT: Self = Self {
        keyword: AlignItemsKeyword::Right,
        safety: AlignmentSafety::Unsafe,
    };
    pub const CENTER: Self = Self {
        keyword: AlignItemsKeyword::Center,
        safety: AlignmentSafety::Unsafe,
    };
    pub const BASELINE: Self = Self {
        keyword: AlignItemsKeyword::Baseline,
        safety: AlignmentSafety::Unsafe,
    };
    pub const STRETCH: Self = Self {
        keyword: AlignItemsKeyword::Stretch,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SAFE_START: Self = Self {
        keyword: AlignItemsKeyword::Start,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_END: Self = Self {
        keyword: AlignItemsKeyword::End,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_FLEX_START: Self = Self {
        keyword: AlignItemsKeyword::FlexStart,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_FLEX_END: Self = Self {
        keyword: AlignItemsKeyword::FlexEnd,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_SELF_START: Self = Self {
        keyword: AlignItemsKeyword::SelfStart,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_SELF_END: Self = Self {
        keyword: AlignItemsKeyword::SelfEnd,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_LEFT: Self = Self {
        keyword: AlignItemsKeyword::Left,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_RIGHT: Self = Self {
        keyword: AlignItemsKeyword::Right,
        safety: AlignmentSafety::Safe,
    };
    pub const SAFE_CENTER: Self = Self {
        keyword: AlignItemsKeyword::Center,
        safety: AlignmentSafety::Safe,
    };
}

pub type AlignSelf = AlignItems;
pub type JustifyItems = AlignItems;
pub type JustifySelf = AlignItems;

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum AlignContentKeyword {
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    SpaceBetween,
    SpaceEvenly,
    SpaceAround,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub struct AlignContent {
    pub keyword: AlignContentKeyword,
    pub safety: AlignmentSafety,
}

impl AlignContent {
    pub const START: Self = Self {
        keyword: AlignContentKeyword::Start,
        safety: AlignmentSafety::Unsafe,
    };
    pub const END: Self = Self {
        keyword: AlignContentKeyword::End,
        safety: AlignmentSafety::Unsafe,
    };
    pub const FLEX_START: Self = Self {
        keyword: AlignContentKeyword::FlexStart,
        safety: AlignmentSafety::Unsafe,
    };
    pub const FLEX_END: Self = Self {
        keyword: AlignContentKeyword::FlexEnd,
        safety: AlignmentSafety::Unsafe,
    };
    pub const CENTER: Self = Self {
        keyword: AlignContentKeyword::Center,
        safety: AlignmentSafety::Unsafe,
    };
    pub const STRETCH: Self = Self {
        keyword: AlignContentKeyword::Stretch,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SPACE_BETWEEN: Self = Self {
        keyword: AlignContentKeyword::SpaceBetween,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SPACE_EVENLY: Self = Self {
        keyword: AlignContentKeyword::SpaceEvenly,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SPACE_AROUND: Self = Self {
        keyword: AlignContentKeyword::SpaceAround,
        safety: AlignmentSafety::Unsafe,
    };
    pub const SAFE_CENTER: Self = Self {
        keyword: AlignContentKeyword::Center,
        safety: AlignmentSafety::Safe,
    };
}

pub type JustifyContent = AlignContent;

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
#[repr(u8)]
pub enum GridAutoFlow {
    #[default]
    Row,
    Column,
    RowDense,
    ColumnDense,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub struct GridIndex(pub i16);

impl GridIndex {
    pub const fn as_i16(self) -> i16 {
        self.0
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Hash)]
pub enum GridPlacement<S = String> {
    #[default]
    Auto,
    Line(GridIndex),
    Span(u16),
    NamedLine(S, i16),
    NamedSpan(S, u16),
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct MinTrackSizingFunction(pub(crate) CompactLength);

impl MinTrackSizingFunction {
    pub const AUTO: Self = Self(CompactLength::AUTO);
    pub const MIN_CONTENT: Self = Self(CompactLength::MIN_CONTENT);
    pub const MAX_CONTENT: Self = Self(CompactLength::MAX_CONTENT);

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }

    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }

    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }

    pub fn expand(self) -> ExpandedMinTrackSizingFunction {
        match self.0.tag() {
            CompactLength::AUTO_TAG => ExpandedMinTrackSizingFunction::Auto,
            CompactLength::MIN_CONTENT_TAG => ExpandedMinTrackSizingFunction::MinContent,
            CompactLength::MAX_CONTENT_TAG => ExpandedMinTrackSizingFunction::MaxContent,
            CompactLength::LENGTH_TAG => ExpandedMinTrackSizingFunction::Length(self.0.value()),
            CompactLength::PERCENT_TAG => ExpandedMinTrackSizingFunction::Percent(self.0.value()),
            CompactLength::CALC_TAG => ExpandedMinTrackSizingFunction::Calc(self.0.calc_value()),
            _ => ExpandedMinTrackSizingFunction::Auto,
        }
    }
}

impl From<LengthPercentageAuto> for MinTrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self(v.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ExpandedMinTrackSizingFunction {
    Auto,
    MinContent,
    MaxContent,
    Length(f32),
    Percent(f32),
    Calc(*const ()),
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct MaxTrackSizingFunction(pub(crate) CompactLength);

impl MaxTrackSizingFunction {
    pub const AUTO: Self = Self(CompactLength::AUTO);
    pub const MIN_CONTENT: Self = Self(CompactLength::MIN_CONTENT);
    pub const MAX_CONTENT: Self = Self(CompactLength::MAX_CONTENT);

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }

    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }

    pub const fn fr(val: f32) -> Self {
        Self(CompactLength::fr(val))
    }

    pub fn fit_content(val: LengthPercentage) -> Self {
        match val.expand() {
            ExpandedLengthPercentage::Length(v) => Self(CompactLength::fit_content_px(v)),
            ExpandedLengthPercentage::Percent(v) => Self(CompactLength::fit_content_percent(v)),
            ExpandedLengthPercentage::Calc(ptr) => Self(CompactLength::calc(ptr)),
        }
    }

    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }

    pub fn expand(self) -> ExpandedMaxTrackSizingFunction {
        match self.0.tag() {
            CompactLength::AUTO_TAG => ExpandedMaxTrackSizingFunction::Auto,
            CompactLength::MIN_CONTENT_TAG => ExpandedMaxTrackSizingFunction::MinContent,
            CompactLength::MAX_CONTENT_TAG => ExpandedMaxTrackSizingFunction::MaxContent,
            CompactLength::LENGTH_TAG => ExpandedMaxTrackSizingFunction::Length(self.0.value()),
            CompactLength::PERCENT_TAG => ExpandedMaxTrackSizingFunction::Percent(self.0.value()),
            CompactLength::FR_TAG => ExpandedMaxTrackSizingFunction::Fr(self.0.value()),
            CompactLength::FIT_CONTENT_PX_TAG => {
                ExpandedMaxTrackSizingFunction::FitContentPx(self.0.value())
            }
            CompactLength::FIT_CONTENT_PERCENT_TAG => {
                ExpandedMaxTrackSizingFunction::FitContentPercent(self.0.value())
            }
            CompactLength::CALC_TAG => ExpandedMaxTrackSizingFunction::Calc(self.0.calc_value()),
            _ => ExpandedMaxTrackSizingFunction::Auto,
        }
    }
}

impl From<LengthPercentageAuto> for MaxTrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self(v.0)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ExpandedMaxTrackSizingFunction {
    Auto,
    MinContent,
    MaxContent,
    Length(f32),
    Percent(f32),
    Fr(f32),
    FitContentPx(f32),
    FitContentPercent(f32),
    Calc(*const ()),
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TrackSizingFunction {
    pub min: MinTrackSizingFunction,
    pub max: MaxTrackSizingFunction,
}

impl From<LengthPercentageAuto> for TrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self {
            min: MinTrackSizingFunction(v.0),
            max: MaxTrackSizingFunction(v.0),
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum RepetitionCount {
    Count(u16),
    AutoFill,
    AutoFit,
}

#[derive(Clone, PartialEq, Debug)]
pub struct GridTemplateRepetition<S = String> {
    pub count: RepetitionCount,
    pub tracks: Vec<TrackSizingFunction>,
    pub line_names: Vec<Vec<S>>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum GridTemplateComponent<S = String> {
    Single(TrackSizingFunction),
    Repeat(GridTemplateRepetition<S>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Multicol {
    pub count: Option<u16>,
    pub width: Option<f32>,
    pub gap: f32,
    pub used_height: Option<f32>,
    pub overflow: Option<Rect<f32>>,
}

impl Multicol {
    pub fn columns(&self, available: f32) -> (u32, f32) {
        let gap = self.gap;
        let fit = |w: f32| (((available + gap) / (w + gap)).floor() as u32).max(1);
        let n = match (self.count, self.width) {
            (Some(n), None) => {
                let n = n.max(1) as u32;
                return (n, ((available - (n - 1) as f32 * gap) / n as f32).max(0.0));
            }
            (None, Some(w)) => fit(w),
            (Some(n), Some(w)) => fit(w).min(n.max(1) as u32),
            (None, None) => 1,
        };
        (n, ((available + gap) / n as f32 - gap).max(0.0))
    }
}

#[derive(Clone)]
pub struct CalcOwner(Arc<dyn Send + Sync>);

impl PartialEq for CalcOwner {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl core::fmt::Debug for CalcOwner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "CalcOwner({:p})", Arc::as_ptr(&self.0))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct RareStyle<S = String> {
    pub absolute_clearance: Rect<f32>,
    pub inset_credit: u8,
    pub calc_owners: Vec<CalcOwner>,
    pub grid_template_rows: Vec<GridTemplateComponent<S>>,
    pub grid_template_columns: Vec<GridTemplateComponent<S>>,
    pub grid_auto_rows: Vec<TrackSizingFunction>,
    pub grid_auto_columns: Vec<TrackSizingFunction>,
    pub grid_template_column_names: Vec<Vec<S>>,
    pub grid_template_row_names: Vec<Vec<S>>,
    pub grid_line_limit: u16,
    pub grid_row: Line<GridPlacement<S>>,
    pub grid_column: Line<GridPlacement<S>>,
    pub multicol: Option<Multicol>,
}

impl<S> RareStyle<S> {
    pub const DEFAULT: Self = Self {
        absolute_clearance: Rect::ZERO,
        inset_credit: 0,
        calc_owners: Vec::new(),
        grid_template_rows: Vec::new(),
        grid_template_columns: Vec::new(),
        grid_auto_rows: Vec::new(),
        grid_auto_columns: Vec::new(),
        grid_template_column_names: Vec::new(),
        grid_template_row_names: Vec::new(),
        grid_line_limit: 10_000,
        grid_row: Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        grid_column: Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        multicol: None,
    };

    pub fn keep_calc<T: Send + Sync + 'static>(&mut self, owner: Arc<T>) {
        self.calc_owners.push(CalcOwner(owner));
    }
}

impl<S> Default for RareStyle<S> {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Debug)]
pub struct Rare<S = String>(Option<Box<RareStyle<S>>>);

impl<S: PartialEq> PartialEq for Rare<S> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            (Some(a), None) => **a == RareStyle::DEFAULT,
            (None, Some(b)) => **b == RareStyle::DEFAULT,
        }
    }
}

impl<S> Rare<S> {
    pub fn is_initial(&self) -> bool {
        self.0.is_none()
    }
}

impl<S> Default for Rare<S> {
    fn default() -> Self {
        Self(None)
    }
}

impl<S> From<RareStyle<S>> for Rare<S>
where
    S: PartialEq,
{
    fn from(style: RareStyle<S>) -> Self {
        if style == RareStyle::DEFAULT {
            Self(None)
        } else {
            Self(Some(Box::new(style)))
        }
    }
}

impl Deref for Rare<String> {
    type Target = RareStyle<String>;
    fn deref(&self) -> &Self::Target {
        static DEFAULT_RARE: RareStyle<String> = RareStyle::DEFAULT;
        self.0.as_deref().unwrap_or(&DEFAULT_RARE)
    }
}

impl DerefMut for Rare<String> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.get_or_insert_with(|| Box::new(RareStyle::DEFAULT))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Style {
    pub display: Display,
    pub direction: Direction,
    pub item_is_replaced: bool,
    pub item_is_table: bool,
    pub box_sizing: BoxSizing,
    pub position: Position,
    pub overflow: Point<Overflow>,
    pub scrollbar_width: f32,
    pub size: Size<Dimension>,
    pub min_size: Size<LengthPercentageAuto>,
    pub max_size: Size<LengthPercentageAuto>,
    pub aspect_ratio: Option<f32>,
    pub aspect_ratio_pair: Option<[f32; 2]>,
    pub aspect_ratio_content_box: bool,
    pub inset: Rect<LengthPercentageAuto>,
    pub margin: Rect<LengthPercentageAuto>,
    pub padding: Rect<LengthPercentage>,
    pub border: Rect<LengthPercentage>,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_basis: Dimension,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub justify_content: Option<JustifyContent>,
    pub align_items: Option<AlignItems>,
    pub align_self: Option<AlignSelf>,
    pub align_content: Option<AlignContent>,
    pub justify_items: Option<JustifyItems>,
    pub justify_self: Option<JustifySelf>,
    pub gap: Size<LengthPercentage>,
    pub grid_auto_flow: GridAutoFlow,
    pub rare: Rare<String>,
}

impl Style {
    pub const DEFAULT: Self = Self {
        display: Display::Block,
        direction: Direction::Ltr,
        item_is_replaced: false,
        item_is_table: false,
        box_sizing: BoxSizing::BorderBox,
        position: Position::Static,
        overflow: Point {
            x: Overflow::Visible,
            y: Overflow::Visible,
        },
        scrollbar_width: 0.0,
        size: Size {
            width: Dimension::AUTO,
            height: Dimension::AUTO,
        },
        min_size: Size {
            width: LengthPercentageAuto::AUTO,
            height: LengthPercentageAuto::AUTO,
        },
        max_size: Size {
            width: LengthPercentageAuto::AUTO,
            height: LengthPercentageAuto::AUTO,
        },
        aspect_ratio: None,
        aspect_ratio_pair: None,
        aspect_ratio_content_box: false,
        inset: Rect {
            left: LengthPercentageAuto::AUTO,
            right: LengthPercentageAuto::AUTO,
            top: LengthPercentageAuto::AUTO,
            bottom: LengthPercentageAuto::AUTO,
        },
        margin: Rect {
            left: LengthPercentageAuto::ZERO,
            right: LengthPercentageAuto::ZERO,
            top: LengthPercentageAuto::ZERO,
            bottom: LengthPercentageAuto::ZERO,
        },
        padding: Rect {
            left: LengthPercentage::ZERO,
            right: LengthPercentage::ZERO,
            top: LengthPercentage::ZERO,
            bottom: LengthPercentage::ZERO,
        },
        border: Rect {
            left: LengthPercentage::ZERO,
            right: LengthPercentage::ZERO,
            top: LengthPercentage::ZERO,
            bottom: LengthPercentage::ZERO,
        },
        flex_direction: FlexDirection::Row,
        flex_wrap: FlexWrap::NoWrap,
        flex_basis: Dimension::AUTO,
        flex_grow: 0.0,
        flex_shrink: 1.0,
        justify_content: None,
        align_items: None,
        align_self: None,
        align_content: None,
        justify_items: None,
        justify_self: None,
        gap: Size {
            width: LengthPercentage::ZERO,
            height: LengthPercentage::ZERO,
        },
        grid_auto_flow: GridAutoFlow::Row,
        rare: Rare(None),
    };
}

impl Default for Style {
    fn default() -> Self {
        Self::DEFAULT
    }
}

// Style helper constructors matching the ergonomics used across kernel/src.

pub trait FromLength {
    fn from_length(v: f32) -> Self;
}
impl FromLength for LengthPercentage {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
}
impl FromLength for LengthPercentageAuto {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
}
impl FromLength for Dimension {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
}
impl FromLength for MinTrackSizingFunction {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
}
impl FromLength for MaxTrackSizingFunction {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
}
impl FromLength for TrackSizingFunction {
    fn from_length(v: f32) -> Self {
        Self {
            min: MinTrackSizingFunction::length(v),
            max: MaxTrackSizingFunction::length(v),
        }
    }
}

pub trait FromPercent {
    fn from_percent(v: f32) -> Self;
}
impl FromPercent for LengthPercentage {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
}
impl FromPercent for LengthPercentageAuto {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
}
impl FromPercent for Dimension {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
}
impl FromPercent for MinTrackSizingFunction {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
}
impl FromPercent for MaxTrackSizingFunction {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
}
impl FromPercent for TrackSizingFunction {
    fn from_percent(v: f32) -> Self {
        Self {
            min: MinTrackSizingFunction::percent(v),
            max: MaxTrackSizingFunction::percent(v),
        }
    }
}

pub trait HasAuto {
    const AUTO_VAL: Self;
}
impl HasAuto for LengthPercentageAuto {
    const AUTO_VAL: Self = Self::AUTO;
}
impl HasAuto for Dimension {
    const AUTO_VAL: Self = Self::AUTO;
}
impl HasAuto for MinTrackSizingFunction {
    const AUTO_VAL: Self = Self::AUTO;
}
impl HasAuto for MaxTrackSizingFunction {
    const AUTO_VAL: Self = Self::AUTO;
}
impl HasAuto for TrackSizingFunction {
    const AUTO_VAL: Self = Self {
        min: MinTrackSizingFunction::AUTO,
        max: MaxTrackSizingFunction::AUTO,
    };
}

pub trait HasZero {
    const ZERO_VAL: Self;
}
impl HasZero for LengthPercentage {
    const ZERO_VAL: Self = Self::ZERO;
}
impl HasZero for LengthPercentageAuto {
    const ZERO_VAL: Self = Self::ZERO;
}
impl HasZero for Dimension {
    const ZERO_VAL: Self = Self::ZERO;
}
impl<T: HasZero + Copy> HasZero for Rect<T> {
    const ZERO_VAL: Self = Rect {
        left: T::ZERO_VAL,
        right: T::ZERO_VAL,
        top: T::ZERO_VAL,
        bottom: T::ZERO_VAL,
    };
}

pub trait HasMinContent {
    const MIN_CONTENT_VAL: Self;
}
impl HasMinContent for MinTrackSizingFunction {
    const MIN_CONTENT_VAL: Self = Self::MIN_CONTENT;
}
impl HasMinContent for MaxTrackSizingFunction {
    const MIN_CONTENT_VAL: Self = Self::MIN_CONTENT;
}
impl HasMinContent for TrackSizingFunction {
    const MIN_CONTENT_VAL: Self = Self {
        min: MinTrackSizingFunction::MIN_CONTENT,
        max: MaxTrackSizingFunction::MIN_CONTENT,
    };
}

pub trait HasMaxContent {
    const MAX_CONTENT_VAL: Self;
}
impl HasMaxContent for MinTrackSizingFunction {
    const MAX_CONTENT_VAL: Self = Self::MAX_CONTENT;
}
impl HasMaxContent for MaxTrackSizingFunction {
    const MAX_CONTENT_VAL: Self = Self::MAX_CONTENT;
}
impl HasMaxContent for TrackSizingFunction {
    const MAX_CONTENT_VAL: Self = Self {
        min: MinTrackSizingFunction::MAX_CONTENT,
        max: MaxTrackSizingFunction::MAX_CONTENT,
    };
}

pub trait FromFr {
    fn from_fr(v: f32) -> Self;
}
impl FromFr for MaxTrackSizingFunction {
    fn from_fr(v: f32) -> Self {
        Self::fr(v)
    }
}
impl FromFr for TrackSizingFunction {
    fn from_fr(v: f32) -> Self {
        Self {
            min: MinTrackSizingFunction::AUTO,
            max: MaxTrackSizingFunction::fr(v),
        }
    }
}

pub fn length<T: FromLength>(v: f32) -> T {
    T::from_length(v)
}

pub fn percent<T: FromPercent>(v: f32) -> T {
    T::from_percent(v)
}

pub fn auto<T: HasAuto>() -> T {
    T::AUTO_VAL
}

pub fn zero<T: HasZero>() -> T {
    T::ZERO_VAL
}

pub fn min_content<T: HasMinContent>() -> T {
    T::MIN_CONTENT_VAL
}

pub fn max_content<T: HasMaxContent>() -> T {
    T::MAX_CONTENT_VAL
}

pub fn fr<T: FromFr>(v: f32) -> T {
    T::from_fr(v)
}

pub fn fit_content(v: LengthPercentage) -> TrackSizingFunction {
    TrackSizingFunction {
        min: MinTrackSizingFunction::AUTO,
        max: MaxTrackSizingFunction::fit_content(v),
    }
}

pub fn minmax(min: MinTrackSizingFunction, max: MaxTrackSizingFunction) -> TrackSizingFunction {
    TrackSizingFunction { min, max }
}

impl<T: FromLength + Copy> Rect<T> {
    pub fn length(v: f32) -> Self {
        let x = T::from_length(v);
        Self {
            left: x,
            right: x,
            top: x,
            bottom: x,
        }
    }
}

impl<T: HasZero + Copy> Rect<T> {
    pub fn zero() -> Self {
        let x = T::ZERO_VAL;
        Self {
            left: x,
            right: x,
            top: x,
            bottom: x,
        }
    }
}

impl<T: HasAuto + Copy> Rect<T> {
    pub fn auto() -> Self {
        let x = T::AUTO_VAL;
        Self {
            left: x,
            right: x,
            top: x,
            bottom: x,
        }
    }
}

impl<S> FromLength for GridTemplateComponent<S> {
    fn from_length(v: f32) -> Self {
        GridTemplateComponent::Single(TrackSizingFunction::from_length(v))
    }
}

impl<S> HasAuto for GridPlacement<S> {
    const AUTO_VAL: Self = GridPlacement::Auto;
}

pub trait FromGridLine {
    fn from_line(i: i16) -> Self;
    fn from_span(n: u16) -> Self;
}

impl<S> FromGridLine for GridPlacement<S> {
    fn from_line(i: i16) -> Self {
        GridPlacement::Line(GridIndex(i))
    }

    fn from_span(n: u16) -> Self {
        GridPlacement::Span(n)
    }
}

pub fn line<T: FromGridLine>(i: i16) -> T {
    T::from_line(i)
}

pub fn span<T: FromGridLine>(n: u16) -> T {
    T::from_span(n)
}
