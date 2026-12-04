//! Pure-Rust geometry, CSS style value, and layout I/O types for `exact-kernel`'s
//! `exact-layout*` solver adapter.

use std::fmt;
use std::ops::{Add, Sub};

/// Opaque handle to a node inside [`super::TaffyTree`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub(crate) u64);

impl From<u64> for NodeId {
    fn from(v: u64) -> Self {
        Self(v)
    }
}

impl From<usize> for NodeId {
    fn from(v: usize) -> Self {
        Self(v as u64)
    }
}

impl From<NodeId> for u64 {
    fn from(v: NodeId) -> Self {
        v.0
    }
}

impl From<NodeId> for usize {
    fn from(v: NodeId) -> Self {
        v.0 as usize
    }
}

/// Solver error returned by tree operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaffyError {
    /// Handle refers to a missing or removed node.
    InvalidInputNode(NodeId),
    /// Child index out of bounds.
    ChildIndexOutOfBounds {
        parent: NodeId,
        child_index: usize,
        child_count: usize,
    },
    /// Layout engine failure.
    Engine(String),
}

impl fmt::Display for TaffyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInputNode(id) => write!(f, "invalid node {:?}", id),
            Self::ChildIndexOutOfBounds {
                parent,
                child_index,
                child_count,
            } => write!(
                f,
                "child index {child_index} out of bounds for {parent:?} (len {child_count})"
            ),
            Self::Engine(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for TaffyError {}

/// 2D point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point<T> {
    pub x: T,
    pub y: T,
}

impl Point<f32> {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };
}

impl<T> Point<T> {
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Point<U> {
        Point {
            x: f(self.x),
            y: f(self.y),
        }
    }
}

/// 2D size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size<T> {
    pub width: T,
    pub height: T,
}

impl Size<f32> {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };
}

impl Size<Option<f32>> {
    pub const NONE: Self = Self {
        width: None,
        height: None,
    };
}

impl<T> Size<T> {
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Size<U> {
        Size {
            width: f(self.width),
            height: f(self.height),
        }
    }
    pub fn zip_map<U, R>(self, other: Size<U>, mut f: impl FnMut(T, U) -> R) -> Size<R> {
        Size {
            width: f(self.width, other.width),
            height: f(self.height, other.height),
        }
    }
}

impl<T: Add<Output = T>> Add for Size<T> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            width: self.width + rhs.width,
            height: self.height + rhs.height,
        }
    }
}

impl<T: Sub<Output = T>> Sub for Size<T> {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self {
            width: self.width - rhs.width,
            height: self.height - rhs.height,
        }
    }
}

impl Size<Option<f32>> {
    pub fn maybe_apply_aspect_ratio(self, aspect_ratio: Option<f32>) -> Self {
        let Some(ratio) = aspect_ratio else {
            return self;
        };
        match (self.width, self.height) {
            (Some(w), None) => Self {
                width: Some(w),
                height: Some(w / ratio),
            },
            (None, Some(h)) => Self {
                width: Some(h * ratio),
                height: Some(h),
            },
            _ => self,
        }
    }

    pub fn maybe_sub(self, rhs: Size<f32>) -> Self {
        Self {
            width: self.width.map(|w| w - rhs.width),
            height: self.height.map(|h| h - rhs.height),
        }
    }

    pub fn maybe_add(self, rhs: Size<f32>) -> Self {
        Self {
            width: self.width.map(|w| w + rhs.width),
            height: self.height.map(|h| h + rhs.height),
        }
    }

    pub fn maybe_clamp(self, min: Self, max: Self) -> Self {
        Self {
            width: self.width.map(|v| {
                let v = max.width.map_or(v, |hi| v.min(hi));
                min.width.map_or(v, |lo| v.max(lo))
            }),
            height: self.height.map(|v| {
                let v = max.height.map_or(v, |hi| v.min(hi));
                min.height.map_or(v, |lo| v.max(lo))
            }),
        }
    }

    pub fn unwrap_or(self, fallback: Size<f32>) -> Size<f32> {
        Size {
            width: self.width.unwrap_or(fallback.width),
            height: self.height.unwrap_or(fallback.height),
        }
    }
}

impl Size<f32> {
    pub fn maybe_clamp(self, min: Size<Option<f32>>, max: Size<Option<f32>>) -> Self {
        Self {
            width: {
                let v = max.width.map_or(self.width, |hi| self.width.min(hi));
                min.width.map_or(v, |lo| v.max(lo))
            },
            height: {
                let v = max.height.map_or(self.height, |hi| self.height.min(hi));
                min.height.map_or(v, |lo| v.max(lo))
            },
        }
    }
    pub fn maybe_max(self, other: Size<Option<f32>>) -> Self {
        Self {
            width: other.width.map_or(self.width, |o| self.width.max(o)),
            height: other.height.map_or(self.height, |o| self.height.max(o)),
        }
    }
    pub fn maybe_min(self, other: Size<Option<f32>>) -> Self {
        Self {
            width: other.width.map_or(self.width, |o| self.width.min(o)),
            height: other.height.map_or(self.height, |o| self.height.min(o)),
        }
    }
}

/// Four-sided rectangle (physical edges).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect<T> {
    pub left: T,
    pub right: T,
    pub top: T,
    pub bottom: T,
}

impl Rect<f32> {
    pub const ZERO: Self = Self {
        left: 0.0,
        right: 0.0,
        top: 0.0,
        bottom: 0.0,
    };
}

impl<T: Copy> Rect<T> {
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Rect<U> {
        Rect {
            left: f(self.left),
            right: f(self.right),
            top: f(self.top),
            bottom: f(self.bottom),
        }
    }
}

impl<T: Add<Output = T> + Copy> Rect<T> {
    pub fn horizontal_axis_sum(&self) -> T {
        self.left + self.right
    }
    pub fn vertical_axis_sum(&self) -> T {
        self.top + self.bottom
    }
    pub fn sum_axes(&self) -> Size<T> {
        Size {
            width: self.left + self.right,
            height: self.top + self.bottom,
        }
    }
}

impl<T: Add<Output = T>> Add for Rect<T> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            left: self.left + rhs.left,
            right: self.right + rhs.right,
            top: self.top + rhs.top,
            bottom: self.bottom + rhs.bottom,
        }
    }
}

/// Start/end pair along one axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Line<T> {
    pub start: T,
    pub end: T,
}

/// Decoded view of a bit-packed [`CompactLength`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DecodedLength {
    Length(f32),
    Percent(f32),
    Auto,
    MinContent,
    MaxContent,
    FitContentPx(f32),
    FitContentPercent(f32),
    Fr(f32),
    Calc(usize),
}

/// Bit-packed 8-byte CSS sizing primitive (zero `unsafe`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CompactLength(u64);

impl fmt::Debug for CompactLength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.decode().fmt(f)
    }
}

impl CompactLength {
    pub const LENGTH_TAG: usize = 1;
    pub const PERCENT_TAG: usize = 2;
    pub const AUTO_TAG: usize = 3;
    pub const MIN_CONTENT_TAG: usize = 11;
    pub const MAX_CONTENT_TAG: usize = 19;
    pub const FIT_CONTENT_PX_TAG: usize = 4;
    pub const FIT_CONTENT_PERCENT_TAG: usize = 5;
    pub const FR_TAG: usize = 6;
    pub const CALC_TAG: usize = 0;

    const fn pack_f32(tag: u64, val: f32) -> Self {
        Self(((val.to_bits() as u64) << 32) | tag)
    }

    pub const ZERO: Self = Self::length(0.0);
    pub const AUTO: Self = Self(3);

    pub const fn length(val: f32) -> Self {
        Self::pack_f32(1, val)
    }
    pub const fn percent(val: f32) -> Self {
        Self::pack_f32(2, val)
    }
    pub const fn auto() -> Self {
        Self(3)
    }
    pub const fn min_content() -> Self {
        Self(11)
    }
    pub const fn max_content() -> Self {
        Self(19)
    }
    pub const fn fit_content_px(val: f32) -> Self {
        Self::pack_f32(4, val)
    }
    pub const fn fit_content_percent(val: f32) -> Self {
        Self::pack_f32(5, val)
    }
    pub const fn fr(val: f32) -> Self {
        Self::pack_f32(6, val)
    }
    pub fn calc(ptr: *const ()) -> Self {
        let addr = ptr as usize as u64;
        debug_assert!(
            addr != 0 && addr & 0b111 == 0,
            "calc handle must be 8-byte aligned"
        );
        Self(addr)
    }

    pub(crate) const fn decode(self) -> DecodedLength {
        let val = f32::from_bits((self.0 >> 32) as u32);
        match self.0 & 0b111 {
            0 if self.0 != 0 => DecodedLength::Calc(self.0 as usize),
            1 => DecodedLength::Length(val),
            2 => DecodedLength::Percent(val),
            3 => match (self.0 >> 3) & 0b11 {
                1 => DecodedLength::MinContent,
                2 => DecodedLength::MaxContent,
                _ => DecodedLength::Auto,
            },
            4 => DecodedLength::FitContentPx(val),
            5 => DecodedLength::FitContentPercent(val),
            6 => DecodedLength::Fr(val),
            _ => DecodedLength::Auto,
        }
    }

    pub const fn tag(self) -> usize {
        match self.0 & 0b111 {
            0 if self.0 != 0 => Self::CALC_TAG,
            3 => (self.0 & 0x1f) as usize,
            t => t as usize,
        }
    }

    pub const fn value(self) -> f32 {
        match self.decode() {
            DecodedLength::Length(v)
            | DecodedLength::Percent(v)
            | DecodedLength::FitContentPx(v)
            | DecodedLength::FitContentPercent(v)
            | DecodedLength::Fr(v) => v,
            DecodedLength::Auto
            | DecodedLength::MinContent
            | DecodedLength::MaxContent
            | DecodedLength::Calc(_) => 0.0,
        }
    }

    pub const fn calc_value(self) -> *const () {
        match self.decode() {
            DecodedLength::Calc(v) => v as *const (),
            _ => std::ptr::null(),
        }
    }

    pub const fn is_calc(self) -> bool {
        self.0 != 0 && (self.0 & 0b111) == 0
    }
    pub const fn is_auto(self) -> bool {
        self.0 == 3
    }
    pub const fn is_length(self) -> bool {
        (self.0 & 0b111) == 1
    }
    pub const fn is_percent(self) -> bool {
        (self.0 & 0b111) == 2
    }
    pub fn is_zero(self) -> bool {
        matches!(self.decode(), DecodedLength::Length(v) | DecodedLength::Percent(v) if v == 0.0)
    }
    pub const fn uses_percentage(self) -> bool {
        matches!(
            self.decode(),
            DecodedLength::Percent(_)
                | DecodedLength::FitContentPercent(_)
                | DecodedLength::Calc(_)
        )
    }
    pub fn into_raw(self) -> Self {
        self
    }
}

/// Dimension value (`length | percent | auto | min-content | max-content | fit-content | calc`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dimension(pub(crate) CompactLength);

impl Default for Dimension {
    fn default() -> Self {
        Self::AUTO
    }
}

impl Dimension {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::AUTO);

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }
    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }
    pub const fn auto() -> Self {
        Self(CompactLength::auto())
    }
    pub const fn min_content() -> Self {
        Self(CompactLength::min_content())
    }
    pub const fn max_content() -> Self {
        Self(CompactLength::max_content())
    }
    pub const fn fit_content() -> Self {
        Self(CompactLength::fit_content_percent(1.0))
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
    pub fn from_length_percentage(lp: LengthPercentage) -> Self {
        Self(lp.0)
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

/// Non-auto length or percentage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthPercentage(pub(crate) CompactLength);

impl Default for LengthPercentage {
    fn default() -> Self {
        Self::ZERO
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
}

/// Expanded form of [`LengthPercentageAuto`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExpandedLengthPercentageAuto {
    Length(f32),
    Percent(f32),
    Auto,
    Calc(*const ()),
}

/// Length, percentage, or `auto`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthPercentageAuto(pub(crate) CompactLength);

impl Default for LengthPercentageAuto {
    fn default() -> Self {
        Self::ZERO
    }
}

impl LengthPercentageAuto {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::AUTO);

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }
    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }
    pub const fn auto() -> Self {
        Self(CompactLength::auto())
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
        match self.0.decode() {
            DecodedLength::Length(v) => ExpandedLengthPercentageAuto::Length(v),
            DecodedLength::Percent(v) => ExpandedLengthPercentageAuto::Percent(v),
            DecodedLength::Calc(v) => ExpandedLengthPercentageAuto::Calc(v as *const ()),
            _ => ExpandedLengthPercentageAuto::Auto,
        }
    }
}

impl From<LengthPercentage> for LengthPercentageAuto {
    fn from(v: LengthPercentage) -> Self {
        Self(v.0)
    }
}

impl From<LengthPercentageAuto> for MinTrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self(v.0)
    }
}

impl From<LengthPercentageAuto> for MaxTrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self(v.0)
    }
}

impl From<LengthPercentageAuto> for TrackSizingFunction {
    fn from(v: LengthPercentageAuto) -> Self {
        Self {
            min: MinTrackSizingFunction(v.0),
            max: MaxTrackSizingFunction(v.0),
        }
    }
}

/// Expanded minimum track sizing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExpandedMinTrackSizingFunction {
    Length(f32),
    Percent(f32),
    Auto,
    MinContent,
    MaxContent,
    Calc(*const ()),
}

/// Minimum track sizing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinTrackSizingFunction(pub(crate) CompactLength);

impl MinTrackSizingFunction {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::auto());
    pub const MIN_CONTENT: Self = Self(CompactLength::min_content());
    pub const MAX_CONTENT: Self = Self(CompactLength::max_content());

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }
    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }
    pub const fn auto() -> Self {
        Self(CompactLength::auto())
    }
    pub const fn min_content() -> Self {
        Self(CompactLength::min_content())
    }
    pub const fn max_content() -> Self {
        Self(CompactLength::max_content())
    }
    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }
    pub const fn into_raw(self) -> CompactLength {
        self.0
    }
    pub fn expand(self) -> ExpandedMinTrackSizingFunction {
        match self.0.decode() {
            DecodedLength::Length(v) => ExpandedMinTrackSizingFunction::Length(v),
            DecodedLength::Percent(v) => ExpandedMinTrackSizingFunction::Percent(v),
            DecodedLength::MinContent => ExpandedMinTrackSizingFunction::MinContent,
            DecodedLength::MaxContent => ExpandedMinTrackSizingFunction::MaxContent,
            DecodedLength::Calc(v) => ExpandedMinTrackSizingFunction::Calc(v as *const ()),
            _ => ExpandedMinTrackSizingFunction::Auto,
        }
    }
}

/// Expanded maximum track sizing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExpandedMaxTrackSizingFunction {
    Length(f32),
    Percent(f32),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
    FitContentPx(f32),
    FitContentPercent(f32),
    Calc(*const ()),
}

/// Maximum track sizing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaxTrackSizingFunction(pub(crate) CompactLength);

impl MaxTrackSizingFunction {
    pub const ZERO: Self = Self(CompactLength::ZERO);
    pub const AUTO: Self = Self(CompactLength::auto());
    pub const MIN_CONTENT: Self = Self(CompactLength::min_content());
    pub const MAX_CONTENT: Self = Self(CompactLength::max_content());

    pub const fn length(val: f32) -> Self {
        Self(CompactLength::length(val))
    }
    pub const fn percent(val: f32) -> Self {
        Self(CompactLength::percent(val))
    }
    pub const fn fr(val: f32) -> Self {
        Self(CompactLength::fr(val))
    }
    pub const fn auto() -> Self {
        Self(CompactLength::auto())
    }
    pub const fn min_content() -> Self {
        Self(CompactLength::min_content())
    }
    pub const fn max_content() -> Self {
        Self(CompactLength::max_content())
    }
    pub const fn fit_content_px(val: f32) -> Self {
        Self(CompactLength::fit_content_px(val))
    }
    pub const fn fit_content_percent(val: f32) -> Self {
        Self(CompactLength::fit_content_percent(val))
    }
    pub fn calc(ptr: *const ()) -> Self {
        Self(CompactLength::calc(ptr))
    }
    pub const fn into_raw(self) -> CompactLength {
        self.0
    }
    pub fn expand(self) -> ExpandedMaxTrackSizingFunction {
        match self.0.decode() {
            DecodedLength::Length(v) => ExpandedMaxTrackSizingFunction::Length(v),
            DecodedLength::Percent(v) => ExpandedMaxTrackSizingFunction::Percent(v),
            DecodedLength::Fr(v) => ExpandedMaxTrackSizingFunction::Fr(v),
            DecodedLength::MinContent => ExpandedMaxTrackSizingFunction::MinContent,
            DecodedLength::MaxContent => ExpandedMaxTrackSizingFunction::MaxContent,
            DecodedLength::FitContentPx(v) => ExpandedMaxTrackSizingFunction::FitContentPx(v),
            DecodedLength::FitContentPercent(v) => {
                ExpandedMaxTrackSizingFunction::FitContentPercent(v)
            }
            DecodedLength::Calc(v) => ExpandedMaxTrackSizingFunction::Calc(v as *const ()),
            _ => ExpandedMaxTrackSizingFunction::Auto,
        }
    }
}

/// Pair of min/max grid track sizing functions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackSizingFunction {
    pub min: MinTrackSizingFunction,
    pub max: MaxTrackSizingFunction,
}

impl TrackSizingFunction {
    pub const AUTO: Self = Self {
        min: MinTrackSizingFunction::AUTO,
        max: MaxTrackSizingFunction::AUTO,
    };
    pub const fn min_sizing_function(self) -> MinTrackSizingFunction {
        self.min
    }
    pub const fn max_sizing_function(self) -> MaxTrackSizingFunction {
        self.max
    }
}

/// Repetition count for `repeat(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RepetitionCount {
    Count(u16),
    AutoFill,
    AutoFit,
}

/// Repeated track list component.
#[derive(Clone, Debug, PartialEq)]
pub struct GridTemplateRepetition<S = String> {
    pub count: RepetitionCount,
    pub tracks: Vec<TrackSizingFunction>,
    pub line_names: Vec<Vec<S>>,
}

/// Single track or `repeat(...)` in a grid template.
#[derive(Clone, Debug, PartialEq)]
pub enum GridTemplateComponent<S = String> {
    Single(TrackSizingFunction),
    Repeat(GridTemplateRepetition<S>),
}

/// Grid line placement value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridPlacement<S = String> {
    #[default]
    Auto,
    Line(i16),
    NamedLine(S, i16),
    Span(u16),
    NamedSpan(S, u16),
}

// Style helpers matching the kernel's lowering call sites.
pub trait TaffyZero {
    const ZERO: Self;
}
pub trait FromLength {
    fn from_length(v: f32) -> Self;
}
pub trait FromPercent {
    fn from_percent(v: f32) -> Self;
}
pub trait FromFr {
    fn from_fr(v: f32) -> Self;
}
pub trait TaffyAuto {
    const AUTO: Self;
}
pub trait TaffyMinContent {
    const MIN_CONTENT: Self;
}
pub trait TaffyMaxContent {
    const MAX_CONTENT: Self;
}
pub trait TaffyFitContent {
    fn fit_content(arg: LengthPercentage) -> Self;
}
pub trait FromLine {
    fn from_line(index: i16) -> Self;
}
pub trait FromSpan {
    fn from_span(count: u16) -> Self;
}

impl TaffyZero for f32 {
    const ZERO: Self = 0.0;
}
impl TaffyZero for Dimension {
    const ZERO: Self = Self::ZERO;
}
impl TaffyZero for LengthPercentage {
    const ZERO: Self = Self::ZERO;
}
impl TaffyZero for LengthPercentageAuto {
    const ZERO: Self = Self::ZERO;
}
impl TaffyZero for MinTrackSizingFunction {
    const ZERO: Self = Self::ZERO;
}
impl TaffyZero for MaxTrackSizingFunction {
    const ZERO: Self = Self::ZERO;
}
impl<T: TaffyZero> TaffyZero for Point<T> {
    const ZERO: Self = Self {
        x: T::ZERO,
        y: T::ZERO,
    };
}
impl<T: TaffyZero> TaffyZero for Size<T> {
    const ZERO: Self = Self {
        width: T::ZERO,
        height: T::ZERO,
    };
}
impl<T: TaffyZero> TaffyZero for Rect<T> {
    const ZERO: Self = Self {
        left: T::ZERO,
        right: T::ZERO,
        top: T::ZERO,
        bottom: T::ZERO,
    };
}

impl<S> FromLine for GridPlacement<S> {
    fn from_line(index: i16) -> Self {
        Self::Line(index)
    }
}
impl<S> FromSpan for GridPlacement<S> {
    fn from_span(count: u16) -> Self {
        Self::Span(count)
    }
}

impl FromLength for Dimension {
    fn from_length(v: f32) -> Self {
        Self::length(v)
    }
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
impl<S> FromLength for GridTemplateComponent<S> {
    fn from_length(v: f32) -> Self {
        Self::Single(TrackSizingFunction::from_length(v))
    }
}

impl FromPercent for Dimension {
    fn from_percent(v: f32) -> Self {
        Self::percent(v)
    }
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

impl TaffyAuto for Dimension {
    const AUTO: Self = Self::AUTO;
}
impl TaffyAuto for LengthPercentageAuto {
    const AUTO: Self = Self::AUTO;
}
impl TaffyAuto for MinTrackSizingFunction {
    const AUTO: Self = Self::AUTO;
}
impl TaffyAuto for MaxTrackSizingFunction {
    const AUTO: Self = Self::AUTO;
}
impl TaffyAuto for TrackSizingFunction {
    const AUTO: Self = Self::AUTO;
}
impl<S> TaffyAuto for GridTemplateComponent<S> {
    const AUTO: Self = Self::Single(TrackSizingFunction::AUTO);
}

impl TaffyMinContent for Dimension {
    const MIN_CONTENT: Self = Self(CompactLength::min_content());
}
impl TaffyMinContent for MinTrackSizingFunction {
    const MIN_CONTENT: Self = Self::MIN_CONTENT;
}
impl TaffyMinContent for MaxTrackSizingFunction {
    const MIN_CONTENT: Self = Self::MIN_CONTENT;
}
impl TaffyMinContent for TrackSizingFunction {
    const MIN_CONTENT: Self = Self {
        min: MinTrackSizingFunction::MIN_CONTENT,
        max: MaxTrackSizingFunction::MIN_CONTENT,
    };
}

impl TaffyMaxContent for Dimension {
    const MAX_CONTENT: Self = Self(CompactLength::max_content());
}
impl TaffyMaxContent for MinTrackSizingFunction {
    const MAX_CONTENT: Self = Self::MAX_CONTENT;
}
impl TaffyMaxContent for MaxTrackSizingFunction {
    const MAX_CONTENT: Self = Self::MAX_CONTENT;
}
impl TaffyMaxContent for TrackSizingFunction {
    const MAX_CONTENT: Self = Self {
        min: MinTrackSizingFunction::MAX_CONTENT,
        max: MaxTrackSizingFunction::MAX_CONTENT,
    };
}

impl TaffyFitContent for TrackSizingFunction {
    fn fit_content(arg: LengthPercentage) -> Self {
        let max = match arg.0.decode() {
            DecodedLength::Percent(v) => MaxTrackSizingFunction::fit_content_percent(v),
            DecodedLength::Length(v) => MaxTrackSizingFunction::fit_content_px(v),
            _ => MaxTrackSizingFunction::fit_content_px(0.0),
        };
        Self {
            min: MinTrackSizingFunction::AUTO,
            max,
        }
    }
}

pub fn zero<T: TaffyZero>() -> T {
    T::ZERO
}
pub fn length<T: FromLength>(v: f32) -> T {
    T::from_length(v)
}
pub fn percent<T: FromPercent>(v: f32) -> T {
    T::from_percent(v)
}
pub fn fr<T: FromFr>(v: f32) -> T {
    T::from_fr(v)
}
pub fn auto<T: TaffyAuto>() -> T {
    T::AUTO
}
pub fn min_content<T: TaffyMinContent>() -> T {
    T::MIN_CONTENT
}
pub fn max_content<T: TaffyMaxContent>() -> T {
    T::MAX_CONTENT
}
pub fn fit_content<T: TaffyFitContent>(arg: LengthPercentage) -> T {
    T::fit_content(arg)
}
pub fn minmax(min: MinTrackSizingFunction, max: MaxTrackSizingFunction) -> TrackSizingFunction {
    TrackSizingFunction { min, max }
}
pub fn line<T: FromLine>(index: i16) -> T {
    T::from_line(index)
}
pub fn span<T: FromSpan>(count: u16) -> T {
    T::from_span(count)
}
