//! CSS style structs, layout I/O types, and leaf-layout resolution helpers
//! for `exact-kernel`'s `exact-layout*` solver adapter.

use super::types::*;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Display {
    Block,
    #[default]
    Flex,
    Grid,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Position {
    #[default]
    Relative,
    Absolute,
    Static,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Overflow {
    #[default]
    Visible,
    Clip,
    Hidden,
    Scroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BoxSizing {
    #[default]
    BorderBox,
    ContentBox,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
    RowReverse,
    ColumnReverse,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FlexWrap {
    #[default]
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlignItems {
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    Stretch,
    SelfStart,
    SelfEnd,
    Left,
    Right,
    SafeCenter,
    SafeStart,
    SafeEnd,
    SafeSelfStart,
    SafeSelfEnd,
    SafeFlexStart,
    SafeFlexEnd,
    SafeLeft,
    SafeRight,
}

impl AlignItems {
    pub const START: Self = Self::Start;
    pub const END: Self = Self::End;
    pub const FLEX_START: Self = Self::FlexStart;
    pub const FLEX_END: Self = Self::FlexEnd;
    pub const CENTER: Self = Self::Center;
    pub const BASELINE: Self = Self::Baseline;
    pub const STRETCH: Self = Self::Stretch;
    pub const SELF_START: Self = Self::SelfStart;
    pub const SELF_END: Self = Self::SelfEnd;
    pub const LEFT: Self = Self::Left;
    pub const RIGHT: Self = Self::Right;
    pub const SAFE_CENTER: Self = Self::SafeCenter;
    pub const SAFE_START: Self = Self::SafeStart;
    pub const SAFE_END: Self = Self::SafeEnd;
    pub const SAFE_SELF_START: Self = Self::SafeSelfStart;
    pub const SAFE_SELF_END: Self = Self::SafeSelfEnd;
    pub const SAFE_FLEX_START: Self = Self::SafeFlexStart;
    pub const SAFE_FLEX_END: Self = Self::SafeFlexEnd;
    pub const SAFE_LEFT: Self = Self::SafeLeft;
    pub const SAFE_RIGHT: Self = Self::SafeRight;
}

pub type AlignSelf = AlignItems;
pub type JustifyItems = AlignItems;
pub type JustifySelf = AlignItems;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlignContent {
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    SafeCenter,
    Stretch,
    SpaceBetween,
    SpaceEvenly,
    SpaceAround,
}

impl AlignContent {
    pub const START: Self = Self::Start;
    pub const END: Self = Self::End;
    pub const FLEX_START: Self = Self::FlexStart;
    pub const FLEX_END: Self = Self::FlexEnd;
    pub const CENTER: Self = Self::Center;
    pub const SAFE_CENTER: Self = Self::SafeCenter;
    pub const STRETCH: Self = Self::Stretch;
    pub const SPACE_BETWEEN: Self = Self::SpaceBetween;
    pub const SPACE_EVENLY: Self = Self::SpaceEvenly;
    pub const SPACE_AROUND: Self = Self::SpaceAround;
}

pub type JustifyContent = AlignContent;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridAutoFlow {
    #[default]
    Row,
    Column,
    RowDense,
    ColumnDense,
}

/// Multi-column configuration attached to a container.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Multicol {
    pub count: Option<u16>,
    pub width: Option<f32>,
    pub gap: f32,
    pub used_height: Option<f32>,
    pub overflow: Option<Rect<f32>>,
}

impl Multicol {
    /// CSS Multi-column Layout 1 §3.4 pseudo-algorithm for used column count and width.
    pub fn columns(&self, available: f32) -> (u32, f32) {
        let gap = self.gap;
        let fit = |w: f32| (((available + gap) / (w + gap)).floor() as u32).max(1);
        let n = match (self.count, self.width) {
            (Some(n), None) => {
                let n = u32::from(n.max(1));
                return (n, ((available - (n - 1) as f32 * gap) / n as f32).max(0.0));
            }
            (None, Some(w)) => fit(w),
            (Some(n), Some(w)) => fit(w).min(u32::from(n.max(1))),
            (None, None) => 1,
        };
        (n, ((available + gap) / n as f32 - gap).max(0.0))
    }
}

/// Infrequently used style properties (grid templates, placements, multicol, calc ownership).
#[derive(Clone, Debug)]
pub struct RareStyle {
    pub grid_template_columns: Vec<GridTemplateComponent<String>>,
    pub grid_template_column_names: Vec<Vec<String>>,
    pub grid_template_rows: Vec<GridTemplateComponent<String>>,
    pub grid_template_row_names: Vec<Vec<String>>,
    pub grid_auto_columns: Vec<TrackSizingFunction>,
    pub grid_auto_rows: Vec<TrackSizingFunction>,
    pub grid_column: Line<GridPlacement<String>>,
    pub grid_row: Line<GridPlacement<String>>,
    pub grid_line_limit: u16,
    pub absolute_clearance: Rect<f32>,
    pub inset_credit: u8,
    pub multicol: Option<Multicol>,
    pub(crate) calc_owners: Vec<Arc<dyn Any + Send + Sync>>,
}

impl Default for RareStyle {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl PartialEq for RareStyle {
    fn eq(&self, other: &Self) -> bool {
        self.grid_template_columns == other.grid_template_columns
            && self.grid_template_column_names == other.grid_template_column_names
            && self.grid_template_rows == other.grid_template_rows
            && self.grid_template_row_names == other.grid_template_row_names
            && self.grid_auto_columns == other.grid_auto_columns
            && self.grid_auto_rows == other.grid_auto_rows
            && self.grid_column == other.grid_column
            && self.grid_row == other.grid_row
            && self.grid_line_limit == other.grid_line_limit
            && self.absolute_clearance == other.absolute_clearance
            && self.inset_credit == other.inset_credit
            && self.multicol == other.multicol
    }
}

impl RareStyle {
    pub const DEFAULT: Self = Self {
        grid_template_columns: Vec::new(),
        grid_template_column_names: Vec::new(),
        grid_template_rows: Vec::new(),
        grid_template_row_names: Vec::new(),
        grid_auto_columns: Vec::new(),
        grid_auto_rows: Vec::new(),
        grid_column: Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        grid_row: Line {
            start: GridPlacement::Auto,
            end: GridPlacement::Auto,
        },
        grid_line_limit: 10_000,
        absolute_clearance: Rect::ZERO,
        inset_credit: 0,
        multicol: None,
        calc_owners: Vec::new(),
    };
}

/// Copy-on-write rare style storage.
#[derive(Clone, Debug)]
pub struct Rare(Option<Arc<RareStyle>>);

impl PartialEq for Rare {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Default for Rare {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl From<RareStyle> for Rare {
    fn from(value: RareStyle) -> Self {
        if value == RareStyle::DEFAULT && value.calc_owners.is_empty() {
            Self(None)
        } else {
            Self(Some(Arc::new(value)))
        }
    }
}

const DEFAULT_RARE: &RareStyle = &RareStyle::DEFAULT;

impl std::ops::Deref for Rare {
    type Target = RareStyle;
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Some(arc) => arc,
            None => DEFAULT_RARE,
        }
    }
}

impl std::ops::DerefMut for Rare {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(self.0.get_or_insert_with(|| Arc::new(RareStyle::DEFAULT)))
    }
}

impl Rare {
    pub const DEFAULT: Self = Self(None);

    pub fn is_initial(&self) -> bool {
        self.0.is_none()
    }

    pub fn keep_calc<T: Any + Send + Sync + 'static>(&mut self, owner: Arc<T>) {
        self.calc_owners.push(owner);
    }
}

/// Complete lowered layout style for one box.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub display: Display,
    pub item_is_table: bool,
    pub item_is_replaced: bool,
    pub box_sizing: BoxSizing,
    pub direction: Direction,
    pub overflow: Point<Overflow>,
    pub scrollbar_width: f32,
    pub position: Position,
    pub inset: Rect<LengthPercentageAuto>,
    pub size: Size<Dimension>,
    pub min_size: Size<LengthPercentageAuto>,
    pub max_size: Size<LengthPercentageAuto>,
    pub aspect_ratio: Option<f32>,
    pub aspect_ratio_content_box: bool,
    pub margin: Rect<LengthPercentageAuto>,
    pub padding: Rect<LengthPercentage>,
    pub border: Rect<LengthPercentage>,
    pub align_items: Option<AlignItems>,
    pub align_self: Option<AlignSelf>,
    pub justify_items: Option<JustifyItems>,
    pub justify_self: Option<JustifySelf>,
    pub align_content: Option<AlignContent>,
    pub justify_content: Option<JustifyContent>,
    pub gap: Size<LengthPercentage>,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_basis: Dimension,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub grid_auto_flow: GridAutoFlow,
    pub rare: Rare,
}

impl Style {
    pub const DEFAULT: Self = Self {
        display: Display::Flex,
        item_is_table: false,
        item_is_replaced: false,
        box_sizing: BoxSizing::BorderBox,
        direction: Direction::Ltr,
        overflow: Point {
            x: Overflow::Visible,
            y: Overflow::Visible,
        },
        scrollbar_width: 0.0,
        position: Position::Relative,
        inset: Rect {
            left: LengthPercentageAuto::AUTO,
            right: LengthPercentageAuto::AUTO,
            top: LengthPercentageAuto::AUTO,
            bottom: LengthPercentageAuto::AUTO,
        },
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
        aspect_ratio_content_box: false,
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
        align_items: None,
        align_self: None,
        justify_items: None,
        justify_self: None,
        align_content: None,
        justify_content: None,
        gap: Size {
            width: LengthPercentage::ZERO,
            height: LengthPercentage::ZERO,
        },
        flex_direction: FlexDirection::Row,
        flex_wrap: FlexWrap::NoWrap,
        flex_basis: Dimension::AUTO,
        flex_grow: 0.0,
        flex_shrink: 1.0,
        grid_auto_flow: GridAutoFlow::Row,
        rare: Rare::DEFAULT,
    };
}

impl Default for Style {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Available space offer along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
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
    pub fn is_definite(self) -> bool {
        matches!(self, Self::Definite(_))
    }
    pub fn unwrap_or(self, fallback: f32) -> f32 {
        match self {
            Self::Definite(v) => v,
            Self::MinContent | Self::MaxContent => fallback,
        }
    }
    pub fn maybe_sub(self, sub: Option<f32>) -> Self {
        match (self, sub) {
            (Self::Definite(v), Some(s)) => Self::Definite(v - s),
            _ => self,
        }
    }
    pub fn maybe_set(self, val: Option<f32>) -> Self {
        match val {
            Some(v) => Self::Definite(v),
            None => self,
        }
    }
}

impl Size<AvailableSpace> {
    pub const MAX_CONTENT: Self = Self {
        width: AvailableSpace::MaxContent,
        height: AvailableSpace::MaxContent,
    };
    pub const MIN_CONTENT: Self = Self {
        width: AvailableSpace::MinContent,
        height: AvailableSpace::MinContent,
    };
}

impl TaffyMinContent for AvailableSpace {
    const MIN_CONTENT: Self = Self::MinContent;
}
impl TaffyMaxContent for AvailableSpace {
    const MAX_CONTENT: Self = Self::MaxContent;
}
impl TaffyMaxContent for Size<AvailableSpace> {
    const MAX_CONTENT: Self = Size::MAX_CONTENT;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunMode {
    PerformLayout,
    ComputeSize,
    PerformHiddenLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SizingMode {
    ContentSize,
    InherentSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestedAxis {
    Horizontal,
    Vertical,
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Baselines {
    pub first: Option<f32>,
    pub last: Option<f32>,
}

impl Baselines {
    pub const NONE: Self = Self {
        first: None,
        last: None,
    };
    pub const fn from_first(first: Option<f32>) -> Self {
        Self { first, last: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutInput {
    pub run_mode: RunMode,
    pub sizing_mode: SizingMode,
    pub axis: RequestedAxis,
    pub known_dimensions: Size<Option<f32>>,
    pub parent_size: Size<Option<f32>>,
    pub available_space: Size<AvailableSpace>,
    pub vertical_margins_are_collapsible: Line<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutOutput {
    pub size: Size<f32>,
    pub scrollable_overflow_rect: Rect<f32>,
    pub baselines: Baselines,
    pub top_margin: CollapsibleMarginSet,
    pub bottom_margin: CollapsibleMarginSet,
    pub margins_can_collapse_through: bool,
}

impl LayoutOutput {
    pub const HIDDEN: Self = Self {
        size: Size::ZERO,
        scrollable_overflow_rect: Rect::ZERO,
        baselines: Baselines::NONE,
        top_margin: CollapsibleMarginSet::ZERO,
        bottom_margin: CollapsibleMarginSet::ZERO,
        margins_can_collapse_through: false,
    };
    pub const DEFAULT: Self = Self::HIDDEN;

    pub fn from_outer_size(size: Size<f32>) -> Self {
        Self::from_sizes(size, Rect::ZERO)
    }

    pub fn from_sizes(size: Size<f32>, scrollable_overflow_rect: Rect<f32>) -> Self {
        Self::from_sizes_and_baselines(size, scrollable_overflow_rect, Baselines::NONE)
    }

    pub fn from_sizes_and_baselines(
        size: Size<f32>,
        scrollable_overflow_rect: Rect<f32>,
        baselines: Baselines,
    ) -> Self {
        Self {
            size,
            scrollable_overflow_rect,
            baselines,
            ..Self::HIDDEN
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CollapsibleMarginSet {
    pub positive: f32,
    pub negative: f32,
}

impl CollapsibleMarginSet {
    pub const ZERO: Self = Self {
        positive: 0.0,
        negative: 0.0,
    };
}

/// Solved box geometry for a laid-out node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    pub order: u32,
    pub location: Point<f32>,
    pub size: Size<f32>,
    pub scrollable_overflow_rect: Rect<f32>,
    pub scrollbar_size: Size<f32>,
    pub border: Rect<f32>,
    pub padding: Rect<f32>,
    pub margin: Rect<f32>,
}

impl Layout {
    pub const fn new() -> Self {
        Self {
            order: 0,
            location: Point::ZERO,
            size: Size::ZERO,
            scrollable_overflow_rect: Rect::ZERO,
            scrollbar_size: Size::ZERO,
            border: Rect::ZERO,
            padding: Rect::ZERO,
            margin: Rect::ZERO,
        }
    }
    pub fn content_box_width(&self) -> f32 {
        self.size.width
            - self.padding.left
            - self.padding.right
            - self.border.left
            - self.border.right
    }
    pub fn content_box_height(&self) -> f32 {
        self.size.height
            - self.padding.top
            - self.padding.bottom
            - self.border.top
            - self.border.bottom
    }
    pub fn content_box_size(&self) -> Size<f32> {
        Size {
            width: self.content_box_width(),
            height: self.content_box_height(),
        }
    }
    pub fn content_box_x(&self) -> f32 {
        self.location.x + self.border.left + self.padding.left
    }
    pub fn content_box_y(&self) -> f32 {
        self.location.y + self.border.top + self.padding.top
    }
    pub fn scroll_width(&self) -> f32 {
        let padding_box_width =
            self.size.width - self.border.left - self.border.right - self.scrollbar_size.width;
        (self.scrollable_overflow_rect.right - padding_box_width).max(0.0)
    }
    pub fn scroll_height(&self) -> f32 {
        let padding_box_height =
            self.size.height - self.border.top - self.border.bottom - self.scrollbar_size.height;
        (self.scrollable_overflow_rect.bottom - padding_box_height).max(0.0)
    }
}

// Resolution traits matching layout helper call sites.
pub trait MaybeResolve<In, Out> {
    fn maybe_resolve(self, context: In, calc_resolver: impl Fn(*const (), f32) -> f32) -> Out;
}

pub trait ResolveOrZero<TContext, TOutput> {
    fn resolve_or_zero(
        self,
        context: TContext,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> TOutput;
}

pub trait MaybeMath<In, Out> {
    fn maybe_min(self, rhs: In) -> Out;
    fn maybe_max(self, rhs: In) -> Out;
    fn maybe_clamp(self, min: In, max: In) -> Out;
    fn maybe_add(self, rhs: In) -> Out;
    fn maybe_sub(self, rhs: In) -> Out;
}

impl MaybeMath<Option<f32>, Option<f32>> for Option<f32> {
    fn maybe_min(self, rhs: Option<f32>) -> Option<f32> {
        match (self, rhs) {
            (Some(l), Some(r)) => Some(l.min(r)),
            (Some(l), None) => Some(l),
            (None, _) => None,
        }
    }
    fn maybe_max(self, rhs: Option<f32>) -> Option<f32> {
        match (self, rhs) {
            (Some(l), Some(r)) => Some(l.max(r)),
            (Some(l), None) => Some(l),
            (None, _) => None,
        }
    }
    fn maybe_clamp(self, min: Option<f32>, max: Option<f32>) -> Option<f32> {
        self.maybe_min(max).maybe_max(min)
    }
    fn maybe_add(self, rhs: Option<f32>) -> Option<f32> {
        match (self, rhs) {
            (Some(l), Some(r)) => Some(l + r),
            (Some(l), None) => Some(l),
            (None, _) => None,
        }
    }
    fn maybe_sub(self, rhs: Option<f32>) -> Option<f32> {
        match (self, rhs) {
            (Some(l), Some(r)) => Some(l - r),
            (Some(l), None) => Some(l),
            (None, _) => None,
        }
    }
}

impl MaybeMath<f32, Option<f32>> for Option<f32> {
    fn maybe_min(self, rhs: f32) -> Option<f32> {
        self.map(|l| l.min(rhs))
    }
    fn maybe_max(self, rhs: f32) -> Option<f32> {
        self.map(|l| l.max(rhs))
    }
    fn maybe_clamp(self, min: f32, max: f32) -> Option<f32> {
        self.map(|l| l.min(max).max(min))
    }
    fn maybe_add(self, rhs: f32) -> Option<f32> {
        self.map(|l| l + rhs)
    }
    fn maybe_sub(self, rhs: f32) -> Option<f32> {
        self.map(|l| l - rhs)
    }
}

impl MaybeMath<Option<f32>, f32> for f32 {
    fn maybe_min(self, rhs: Option<f32>) -> f32 {
        rhs.map_or(self, |r| self.min(r))
    }
    fn maybe_max(self, rhs: Option<f32>) -> f32 {
        rhs.map_or(self, |r| self.max(r))
    }
    fn maybe_clamp(self, min: Option<f32>, max: Option<f32>) -> f32 {
        self.maybe_min(max).maybe_max(min)
    }
    fn maybe_add(self, rhs: Option<f32>) -> f32 {
        rhs.map_or(self, |r| self + r)
    }
    fn maybe_sub(self, rhs: Option<f32>) -> f32 {
        rhs.map_or(self, |r| self - r)
    }
}

fn resolve_compact(
    raw: CompactLength,
    context: Option<f32>,
    calc_resolver: &impl Fn(*const (), f32) -> f32,
) -> Option<f32> {
    match raw.decode() {
        DecodedLength::Length(v) => Some(v),
        DecodedLength::Percent(p) => context.map(|c| c * p),
        DecodedLength::Calc(ptr) => context.map(|c| calc_resolver(ptr as *const (), c)),
        _ => None,
    }
}

impl MaybeResolve<Option<f32>, Option<f32>> for Dimension {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        resolve_compact(self.0, context, &calc_resolver)
    }
}

impl MaybeResolve<Option<f32>, Option<f32>> for LengthPercentage {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        resolve_compact(self.0, context, &calc_resolver)
    }
}

impl MaybeResolve<Option<f32>, Option<f32>> for LengthPercentageAuto {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Option<f32> {
        resolve_compact(self.0, context, &calc_resolver)
    }
}

impl MaybeResolve<Size<Option<f32>>, Size<Option<f32>>> for Size<Dimension> {
    fn maybe_resolve(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Size<Option<f32>> {
        Size {
            width: resolve_compact(self.width.0, context.width, &calc_resolver),
            height: resolve_compact(self.height.0, context.height, &calc_resolver),
        }
    }
}

impl MaybeResolve<Size<Option<f32>>, Size<Option<f32>>> for Size<LengthPercentageAuto> {
    fn maybe_resolve(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Size<Option<f32>> {
        Size {
            width: resolve_compact(self.width.0, context.width, &calc_resolver),
            height: resolve_compact(self.height.0, context.height, &calc_resolver),
        }
    }
}

impl MaybeResolve<Size<Option<f32>>, Size<Option<f32>>> for Size<LengthPercentage> {
    fn maybe_resolve(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Size<Option<f32>> {
        Size {
            width: resolve_compact(self.width.0, context.width, &calc_resolver),
            height: resolve_compact(self.height.0, context.height, &calc_resolver),
        }
    }
}

impl MaybeResolve<Option<f32>, Rect<Option<f32>>> for Rect<LengthPercentageAuto> {
    fn maybe_resolve(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Rect<Option<f32>> {
        Rect {
            left: resolve_compact(self.left.0, context, &calc_resolver),
            right: resolve_compact(self.right.0, context, &calc_resolver),
            top: resolve_compact(self.top.0, context, &calc_resolver),
            bottom: resolve_compact(self.bottom.0, context, &calc_resolver),
        }
    }
}

impl MaybeResolve<Size<Option<f32>>, Rect<Option<f32>>> for Rect<LengthPercentageAuto> {
    fn maybe_resolve(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Rect<Option<f32>> {
        Rect {
            left: resolve_compact(self.left.0, context.width, &calc_resolver),
            right: resolve_compact(self.right.0, context.width, &calc_resolver),
            top: resolve_compact(self.top.0, context.height, &calc_resolver),
            bottom: resolve_compact(self.bottom.0, context.height, &calc_resolver),
        }
    }
}

impl ResolveOrZero<Option<f32>, f32> for LengthPercentage {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> f32 {
        resolve_compact(self.0, context, &calc_resolver).unwrap_or(0.0)
    }
}

impl ResolveOrZero<Option<f32>, f32> for LengthPercentageAuto {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> f32 {
        resolve_compact(self.0, context, &calc_resolver).unwrap_or(0.0)
    }
}

impl ResolveOrZero<Option<f32>, Rect<f32>> for Rect<LengthPercentage> {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Rect<f32> {
        Rect {
            left: resolve_compact(self.left.0, context, &calc_resolver).unwrap_or(0.0),
            right: resolve_compact(self.right.0, context, &calc_resolver).unwrap_or(0.0),
            top: resolve_compact(self.top.0, context, &calc_resolver).unwrap_or(0.0),
            bottom: resolve_compact(self.bottom.0, context, &calc_resolver).unwrap_or(0.0),
        }
    }
}

impl ResolveOrZero<Option<f32>, Rect<f32>> for Rect<LengthPercentageAuto> {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Rect<f32> {
        Rect {
            left: resolve_compact(self.left.0, context, &calc_resolver).unwrap_or(0.0),
            right: resolve_compact(self.right.0, context, &calc_resolver).unwrap_or(0.0),
            top: resolve_compact(self.top.0, context, &calc_resolver).unwrap_or(0.0),
            bottom: resolve_compact(self.bottom.0, context, &calc_resolver).unwrap_or(0.0),
        }
    }
}

impl ResolveOrZero<Size<Option<f32>>, Size<f32>> for Size<LengthPercentage> {
    fn resolve_or_zero(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Size<f32> {
        Size {
            width: resolve_compact(self.width.0, context.width, &calc_resolver).unwrap_or(0.0),
            height: resolve_compact(self.height.0, context.height, &calc_resolver).unwrap_or(0.0),
        }
    }
}

/// Leaf box layout helper for host-measured text and replaced leaves.
pub fn compute_leaf_layout(
    inputs: LayoutInput,
    style: &Style,
    calc_resolver: impl Fn(*const (), f32) -> f32,
    mut measure_function: impl FnMut(Size<Option<f32>>, Size<AvailableSpace>) -> Size<f32>,
) -> LayoutOutput {
    let LayoutInput {
        known_dimensions,
        parent_size,
        available_space,
        sizing_mode,
        run_mode,
        ..
    } = inputs;

    let padding = if style.padding == Style::DEFAULT.padding {
        Rect::ZERO
    } else {
        style
            .padding
            .resolve_or_zero(parent_size.width, &calc_resolver)
    };
    let border = if style.border == Style::DEFAULT.border {
        Rect::ZERO
    } else {
        style
            .border
            .resolve_or_zero(parent_size.width, &calc_resolver)
    };
    let padding_border = padding + border;
    let pb_sum = padding_border.sum_axes();
    let box_sizing_adj = match style.box_sizing {
        BoxSizing::ContentBox => pb_sum,
        BoxSizing::BorderBox => Size::ZERO,
    };

    let (node_size, node_min_size, node_max_size, aspect_ratio) = match sizing_mode {
        SizingMode::ContentSize => (Size::NONE, Size::NONE, Size::NONE, None),
        SizingMode::InherentSize => {
            let aspect_ratio = style.aspect_ratio;
            let style_size = if style.size == Style::DEFAULT.size {
                Size::NONE
            } else {
                style
                    .size
                    .maybe_resolve(parent_size, &calc_resolver)
                    .maybe_apply_aspect_ratio(aspect_ratio)
                    .maybe_add(box_sizing_adj)
            };
            let style_min = if style.min_size == Style::DEFAULT.min_size {
                Size::NONE
            } else {
                style
                    .min_size
                    .maybe_resolve(parent_size, &calc_resolver)
                    .maybe_apply_aspect_ratio(aspect_ratio)
                    .maybe_add(box_sizing_adj)
            };
            let style_max = if style.max_size == Style::DEFAULT.max_size {
                Size::NONE
            } else {
                style
                    .max_size
                    .maybe_resolve(parent_size, &calc_resolver)
                    .maybe_add(box_sizing_adj)
            };
            (style_size, style_min, style_max, aspect_ratio)
        }
    };

    let known = Size {
        width: known_dimensions.width.or(node_size.width),
        height: known_dimensions.height.or(node_size.height),
    }
    .maybe_clamp(node_min_size, node_max_size)
    .maybe_apply_aspect_ratio(aspect_ratio);

    if run_mode == RunMode::ComputeSize {
        if let (Some(w), Some(h)) = (known.width, known.height) {
            return LayoutOutput::from_outer_size(Size {
                width: w.max(pb_sum.width),
                height: h.max(pb_sum.height),
            });
        }
    }

    let avail = Size {
        width: match known.width {
            Some(w) => AvailableSpace::Definite((w - pb_sum.width).max(0.0)),
            None => match available_space.width {
                AvailableSpace::Definite(w) => AvailableSpace::Definite(
                    (w.maybe_clamp(node_min_size.width, node_max_size.width) - pb_sum.width)
                        .max(0.0),
                ),
                other => other,
            },
        },
        height: match known.height {
            Some(h) => AvailableSpace::Definite((h - pb_sum.height).max(0.0)),
            None => match available_space.height {
                AvailableSpace::Definite(h) => AvailableSpace::Definite(
                    (h.maybe_clamp(node_min_size.height, node_max_size.height) - pb_sum.height)
                        .max(0.0),
                ),
                other => other,
            },
        },
    };

    let content_known = known.maybe_sub(pb_sum).map(|v| v.map(|x| x.max(0.0)));
    let measured = measure_function(content_known, avail);
    let clamped = Size {
        width: known
            .width
            .unwrap_or(measured.width + pb_sum.width)
            .maybe_clamp(node_min_size.width, node_max_size.width)
            .max(pb_sum.width),
        height: known
            .height
            .unwrap_or(measured.height + pb_sum.height)
            .maybe_clamp(node_min_size.height, node_max_size.height)
            .max(pb_sum.height),
    };
    let overflow = Rect {
        left: 0.0,
        top: 0.0,
        right: (measured.width + padding.left + padding.right).max(0.0),
        bottom: (measured.height + padding.top + padding.bottom).max(0.0),
    };
    LayoutOutput::from_sizes_and_baselines(clamped, overflow, Baselines::NONE)
}
