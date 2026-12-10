use exact_layout::*;
use std::num::{NonZeroI16, NonZeroU16, NonZeroU8};

pub trait Css {
    fn css(&self) -> String;
}

impl Css for &'static str {
    fn css(&self) -> String {
        (*self).into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnCount(pub NonZeroU8);

impl Css for ColumnCount {
    fn css(&self) -> String {
        self.0.to_string()
    }
}

impl Css for NonZeroU8 {
    fn css(&self) -> String {
        self.get().to_string()
    }
}

impl Css for NonZeroU16 {
    fn css(&self) -> String {
        self.get().css()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns(pub Option<NonZeroU16>, pub Option<ColumnCount>);

impl Css for Columns {
    fn css(&self) -> String {
        let width = self.0.map_or_else(|| "auto".into(), |v| v.get().css());
        self.1
            .map_or_else(|| width.clone(), |n| format!("{width} {}", n.css()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnFill {
    Auto,
    Balance,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BreakBetween {
    Auto,
    Avoid,
    AvoidColumn,
    Column,
}

impl BreakBetween {
    fn engine(self) -> ColumnBreak {
        match self {
            Self::Auto => ColumnBreak::Auto,
            Self::Avoid | Self::AvoidColumn => ColumnBreak::Avoid,
            Self::Column => ColumnBreak::Force,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BreakInside {
    Auto,
    Avoid,
    AvoidColumn,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecorationBreak {
    Slice,
    Clone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnSpan {
    None,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnRule(pub NonZeroU8);

impl Css for ColumnRule {
    fn css(&self) -> String {
        format!("{}px solid black", self.0)
    }
}

macro_rules! keywords {
    ($($ty:ident { $($variant:ident => $css:literal),+ $(,)? })+) => {
        $(impl Css for $ty {
            fn css(&self) -> String {
                match self {
                    $(Self::$variant => $css,)+
                }.into()
            }
        })+
    };
}
keywords! {
    ColumnFill { Auto => "auto", Balance => "balance" }
    BreakBetween { Auto => "auto", Avoid => "avoid", AvoidColumn => "avoid-column", Column => "column" }
    BreakInside { Auto => "auto", Avoid => "avoid", AvoidColumn => "avoid-column" }
    DecorationBreak { Slice => "slice", Clone => "clone" }
    ColumnSpan { None => "none", All => "all" }
    Display {
        Inline => "inline", None => "none", Block => "block", FlowRoot => "flow-root", InlineBlock => "inline-block",
        Flex => "flex", InlineFlex => "inline-flex", Grid => "grid", InlineGrid => "inline-grid", GridLanes => "grid-lanes", InlineGridLanes => "inline-grid-lanes",
        Table => "table", TableRow => "table-row", TableCell => "table-cell", Contents => "contents",
    }
    Position { Static => "static", Relative => "relative", Absolute => "absolute", Fixed => "fixed", Sticky => "sticky" }
    WritingMode { HorizontalTb => "horizontal-tb", VerticalRl => "vertical-rl", VerticalLr => "vertical-lr", SidewaysRl => "sideways-rl", SidewaysLr => "sideways-lr" }
    Direction { Ltr => "ltr", Rtl => "rtl" }
    BoxSizing { ContentBox => "content-box", BorderBox => "border-box" }
    Overflow { Visible => "visible", Hidden => "hidden", Clip => "clip", Scroll => "scroll", Auto => "auto" }
    FloatSide { None => "none", Left => "left", Right => "right", InlineStart => "inline-start", InlineEnd => "inline-end" }
    ClearSide { None => "none", Left => "left", Right => "right", Both => "both", InlineStart => "inline-start", InlineEnd => "inline-end" }
    FlexDirection { Row => "row", RowReverse => "row-reverse", Column => "column", ColumnReverse => "column-reverse" }
    FlexWrap { Nowrap => "nowrap", Wrap => "wrap", WrapReverse => "wrap-reverse" }
    JustifyContent {
        Normal => "normal", FlexStart => "flex-start", FlexEnd => "flex-end", Start => "start", End => "end",
        Center => "center", SpaceBetween => "space-between", SpaceAround => "space-around",
        SpaceEvenly => "space-evenly", Stretch => "stretch",
    }
    AlignItems {
        Normal => "normal", Stretch => "stretch", Start => "start", End => "end", FlexStart => "flex-start",
        FlexEnd => "flex-end", Center => "center", Baseline => "baseline", LastBaseline => "last baseline",
    }
    AlignSelf {
        Auto => "auto", Normal => "normal", Stretch => "stretch", Start => "start", End => "end",
        FlexStart => "flex-start", FlexEnd => "flex-end", Center => "center", Baseline => "baseline", LastBaseline => "last baseline",
    }
    AlignContent {
        Normal => "normal", Stretch => "stretch", Start => "start", End => "end", FlexStart => "flex-start",
        FlexEnd => "flex-end", Center => "center", SpaceBetween => "space-between", SpaceAround => "space-around",
        SpaceEvenly => "space-evenly", Baseline => "baseline", LastBaseline => "last baseline",
    }
    WhiteSpace {
        Normal => "normal", Nowrap => "nowrap", Pre => "pre", PreWrap => "pre-wrap",
        PreLine => "pre-line", BreakSpaces => "break-spaces",
    }
    TextAlign { Start => "start", End => "end", Left => "left", Right => "right", Center => "center", Justify => "justify" }
    OverflowWrap { Normal => "normal", BreakWord => "break-word", Anywhere => "anywhere" }
    WordBreak { Normal => "normal", BreakAll => "break-all", KeepAll => "keep-all", BreakWord => "break-word" }
    TextWrap { Wrap => "wrap", Nowrap => "nowrap", Balance => "balance" }
    GridFlowAxis { Row => "row", Column => "column" }
}

/// The keywords and signed pixel offset used in an inline formatting context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vertical {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    Offset(i16),
    /// A percentage of the box's line height.
    Percent(i16),
}

impl Vertical {
    fn engine(self) -> VerticalAlign {
        match self {
            Self::Baseline => VerticalAlign::Baseline,
            Self::Sub => VerticalAlign::Sub,
            Self::Super => VerticalAlign::Super,
            Self::Top => VerticalAlign::Top,
            Self::TextTop => VerticalAlign::TextTop,
            Self::Middle => VerticalAlign::Middle,
            Self::Bottom => VerticalAlign::Bottom,
            Self::TextBottom => VerticalAlign::TextBottom,
            Self::Offset(px) => VerticalAlign::Length(LengthValue::Px(f32::from(px))),
            Self::Percent(p) => {
                VerticalAlign::Length(LengthValue::AuthoredPercent(authored(i32::from(p))))
            }
        }
    }
}

impl Css for Vertical {
    fn css(&self) -> String {
        match self {
            Self::Baseline => "baseline",
            Self::Sub => "sub",
            Self::Super => "super",
            Self::Top => "top",
            Self::TextTop => "text-top",
            Self::Middle => "middle",
            Self::Bottom => "bottom",
            Self::TextBottom => "text-bottom",
            Self::Offset(px) => return format!("{px}px"),
            Self::Percent(p) => return format!("{p}%"),
        }
        .into()
    }
}

// The value types admit only declarations CSS accepts: a negative size,
// padding or gap, an `auto` padding, a flexible minimum and a zero grid
// line or repetition have no representation.

macro_rules! quantity {
    ($(#[$doc:meta])* $name:ident($n:ty) $(, $auto:ident)?) => {
        $(#[$doc])*
        // A type admits every value of its kind; the generator draws some.
        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub enum $name {
            $($auto,)?
            Px($n),
            Units($n),
            Percent($n),
        }

        #[allow(dead_code)]
        impl $name {
            pub(crate) fn engine(self) -> LengthValue {
                match self {
                    $(Self::$auto => LengthValue::Auto,)?
                    Self::Px(px) => LengthValue::Px(f32::from(px)),
                    Self::Units(units) => LengthValue::Px(f32::from(units) / 64.),
                    Self::Percent(p) => LengthValue::AuthoredPercent(authored(i32::from(p))),
                }
            }

            fn simpler(self) -> Vec<Self> {
                match self {
                    Self::Px(n) => smaller(i32::from(n)).filter_map(|n| <$n>::try_from(n).ok()).map(Self::Px).collect(),
                    Self::Percent(n) => smaller(i32::from(n)).filter_map(|n| <$n>::try_from(n).ok()).map(Self::Percent).collect(),
                    Self::Units(n) => [0, i32::from(n).signum()].into_iter().filter_map(|n| <$n>::try_from(n).ok()).map(Self::Px).collect(),
                    $(Self::$auto => vec![],)?
                }
            }

            /// A percentage whose fraction of one hundred is not a binary fraction.
            pub fn inexact_percent(self) -> bool {
                matches!(self, Self::Percent(p) if i32::from(p) % 25 != 0)
            }

            pub fn is_zero(self) -> bool {
                matches!(self, Self::Px(0) | Self::Units(0) | Self::Percent(0))
            }
        }

        impl Css for $name {
            fn css(&self) -> String {
                match self {
                    $(Self::$auto => "auto".into(),)?
                    Self::Px(px) => format!("{px}px"),
                    Self::Units(units) => format!("{}px", f64::from(*units) / 64.),
                    Self::Percent(p) => format!("{p}%"),
                }
            }
        }
    };
}

quantity!(
    /// A signed length or `auto`: margins and insets.
    Length(i16),
    Auto
);
quantity!(
    /// A non-negative length or `auto`: preferred and minimum sizes and flex bases.
    Size(u16),
    Auto
);
quantity!(
    /// A non-negative length: padding, gaps and track breadths.
    Extent(u16)
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Maximum {
    None,
    Length(Extent),
}

impl Maximum {
    fn engine(self) -> LengthValue {
        match self {
            Self::None => LengthValue::Auto,
            Self::Length(length) => length.engine(),
        }
    }
}

impl Css for Maximum {
    fn css(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::Length(length) => length.css(),
        }
    }
}

/// A non-negative flex factor in quarters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Factor(pub u16);

impl Factor {
    fn engine(self) -> f32 {
        f32::from(self.0) / 4.
    }
}

impl Css for Factor {
    fn css(&self) -> String {
        self.engine().to_string()
    }
}

impl Css for u16 {
    fn css(&self) -> String {
        format!("{self}px")
    }
}

impl Css for i32 {
    fn css(&self) -> String {
        self.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ratio(pub NonZeroU16, pub NonZeroU16);

impl Ratio {
    pub fn new(width: u16, height: u16) -> Self {
        Self(
            NonZeroU16::new(width).expect("a ratio term is positive"),
            NonZeroU16::new(height).expect("a ratio term is positive"),
        )
    }
}

impl Css for Ratio {
    fn css(&self) -> String {
        format!("{} / {}", self.0, self.1)
    }
}

/// The authored percentage `p%`, as the decimal the declaration writes.
pub(crate) fn authored(p: i32) -> AuthoredPercentage {
    p.to_string()
        .parse()
        .expect("an integer percentage is a decimal")
}

fn unit(px: u16) -> LayoutUnit {
    LayoutUnit::from_raw(i32::from(px) * 64)
}

/// A track breadth that may stand as a minimum: no flexible length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Floor {
    Auto,
    MinContent,
    MaxContent,
    Length(Extent),
}

impl Css for Floor {
    fn css(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::MinContent => "min-content".into(),
            Self::MaxContent => "max-content".into(),
            Self::Length(length) => length.css(),
        }
    }
}

impl Floor {
    fn engine(self) -> GridTrackSize {
        match self {
            Self::Auto => GridTrackSize::Auto,
            Self::MinContent => GridTrackSize::MinContent,
            Self::MaxContent => GridTrackSize::MaxContent,
            Self::Length(length) => GridTrackSize::Length(length.engine()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Breadth {
    Floor(Floor),
    Fraction(NonZeroU16),
    #[cfg(test)]
    FractionTenths(NonZeroU16),
}

impl Css for Breadth {
    fn css(&self) -> String {
        match self {
            Self::Floor(floor) => floor.css(),
            Self::Fraction(fr) => format!("{fr}fr"),
            #[cfg(test)]
            Self::FractionTenths(n) => format!("{}fr", f32::from(n.get()) / 10.),
        }
    }
}

impl Breadth {
    fn engine(self) -> GridTrackSize {
        match self {
            Self::Floor(floor) => floor.engine(),
            Self::Fraction(fr) => GridTrackSize::Fr(f32::from(fr.get())),
            #[cfg(test)]
            Self::FractionTenths(n) => GridTrackSize::Fr(f32::from(n.get()) / 10.),
        }
    }

    pub const AUTO: Self = Self::Floor(Floor::Auto);
    pub const MIN_CONTENT: Self = Self::Floor(Floor::MinContent);
    pub const MAX_CONTENT: Self = Self::Floor(Floor::MaxContent);

    pub fn fr(n: u16) -> Self {
        Self::Fraction(NonZeroU16::new(n).expect("a flexible breadth is positive"))
    }

    pub fn length(length: Extent) -> Self {
        Self::Floor(Floor::Length(length))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Breadth(Breadth),
    MinMax(Floor, Breadth),
    FitContent(Extent),
}

impl Css for Track {
    fn css(&self) -> String {
        match self {
            Self::Breadth(b) => b.css(),
            Self::MinMax(min, max) => format!("minmax({}, {})", min.css(), max.css()),
            Self::FitContent(length) => format!("fit-content({})", length.css()),
        }
    }
}

impl Track {
    fn engine(self) -> GridTrackSize {
        match self {
            Self::Breadth(b) => b.engine(),
            Self::MinMax(min, max) => GridTrackSize::MinMax(Box::new((min.engine(), max.engine()))),
            Self::FitContent(length) => GridTrackSize::FitContent(length.engine()),
        }
    }

    pub fn fixed(px: u16) -> Self {
        Self::Breadth(Breadth::length(Extent::Px(px)))
    }

    fn lengths(self) -> Vec<Extent> {
        let floor = |floor| match floor {
            Floor::Length(length) => vec![length],
            _ => vec![],
        };
        match self {
            Self::Breadth(Breadth::Floor(f)) => floor(f),
            Self::Breadth(_) => vec![],
            Self::MinMax(min, Breadth::Floor(max)) => [floor(min), floor(max)].concat(),
            Self::MinMax(min, _) => floor(min),
            Self::FitContent(length) => vec![length],
        }
    }
}

/// One or more items.
#[derive(Clone, Debug, PartialEq)]
pub struct NonEmpty<T>(pub T, pub Vec<T>);

impl<T: Clone> NonEmpty<T> {
    pub fn one(item: T) -> Self {
        Self(item, vec![])
    }

    pub fn items(&self) -> Vec<T> {
        std::iter::once(self.0.clone())
            .chain(self.1.iter().cloned())
            .collect()
    }
}

impl<T: Css + Clone> Css for NonEmpty<T> {
    fn css(&self) -> String {
        self.items()
            .iter()
            .map(Css::css)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A track list. An automatic repetition admits only fixed breadths beside it.
#[derive(Clone, Debug, PartialEq)]
pub enum Template {
    Tracks(Vec<Track>),
    Repeat {
        before: Vec<Track>,
        count: NonZeroU8,
        tracks: NonEmpty<Track>,
        after: Vec<Track>,
    },
    AutoRepeat {
        before: Vec<Extent>,
        fit: bool,
        tracks: NonEmpty<Extent>,
        after: Vec<Extent>,
    },
}

fn joined<T: Css>(items: &[T]) -> Vec<String> {
    items.iter().map(Css::css).collect()
}

impl Css for Template {
    fn css(&self) -> String {
        let parts = match self {
            Self::Tracks(tracks) => joined(tracks),
            Self::Repeat {
                before,
                count,
                tracks,
                after,
            } => [
                joined(before),
                vec![format!("repeat({count}, {})", tracks.css())],
                joined(after),
            ]
            .concat(),
            Self::AutoRepeat {
                before,
                fit,
                tracks,
                after,
            } => [
                joined(before),
                vec![format!(
                    "repeat({}, {})",
                    if *fit { "auto-fit" } else { "auto-fill" },
                    tracks.css()
                )],
                joined(after),
            ]
            .concat(),
        };
        if parts.is_empty() {
            "none".into()
        } else {
            parts.join(" ")
        }
    }
}

impl Template {
    pub fn tracks(tracks: Vec<Track>) -> Self {
        Self::Tracks(tracks)
    }

    fn write(&self, style: &mut BoxStyle, axis: usize) {
        let engine = |tracks: &[Track]| {
            tracks
                .iter()
                .copied()
                .map(Track::engine)
                .collect::<Vec<_>>()
        };
        let fixed = |lengths: &[Extent]| {
            lengths
                .iter()
                .map(|length| GridTrackSize::Length(length.engine()))
                .collect::<Vec<_>>()
        };
        let (explicit, auto) = match self {
            Self::Tracks(tracks) => (engine(tracks), None),
            Self::Repeat {
                before,
                count,
                tracks,
                after,
            } => {
                let mut explicit = engine(before);
                for _ in 0..count.get() {
                    explicit.extend(engine(&tracks.items()));
                }
                explicit.extend(engine(after));
                (explicit, None)
            }
            Self::AutoRepeat {
                before,
                fit,
                tracks,
                after,
            } => (
                [fixed(before), fixed(after)].concat(),
                Some(GridAutoRepeat {
                    at: before.len(),
                    tracks: fixed(&tracks.items()),
                    fit: *fit,
                }),
            ),
        };
        style.grid_container.auto_repeat[axis] = auto;
        if axis == 0 {
            style.grid.columns = explicit;
        } else {
            style.grid.rows = explicit;
        }
    }

    pub(crate) fn lengths(&self) -> Vec<Extent> {
        match self {
            Self::Tracks(tracks) => tracks.iter().flat_map(|t| t.lengths()).collect(),
            Self::Repeat {
                before,
                tracks,
                after,
                ..
            } => before
                .iter()
                .chain(&tracks.items())
                .chain(after)
                .flat_map(|t| t.lengths())
                .collect(),
            Self::AutoRepeat {
                before,
                tracks,
                after,
                ..
            } => before
                .iter()
                .copied()
                .chain(tracks.items())
                .chain(after.iter().copied())
                .collect(),
        }
    }
}

/// A grid line: a nonzero line number or a positive span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    Auto,
    Line(NonZeroI16),
    Span(NonZeroU16),
}

impl Line {
    pub fn line(n: i16) -> Self {
        Self::Line(NonZeroI16::new(n).expect("a grid line number is nonzero"))
    }

    pub fn span(n: u16) -> Self {
        Self::Span(NonZeroU16::new(n).expect("a grid span is positive"))
    }

    fn engine(self) -> GridLine {
        match self {
            Self::Auto => GridLine::Auto,
            Self::Line(n) => GridLine::Line(i32::from(n.get())),
            Self::Span(n) => GridLine::Span(u32::from(n.get()).try_into().unwrap()),
        }
    }
}

impl Css for Line {
    fn css(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::Line(n) => n.to_string(),
            Self::Span(n) => format!("span {n}"),
        }
    }
}

/// A position `justify-items` and `justify-self` accept, with or without `safe`.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Start,
    End,
    Center,
    FlexStart,
    FlexEnd,
    SelfStart,
    SelfEnd,
    Left,
    Right,
}

/// A `justify-items` value. `auto` is a `justify-self` value only.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Justify {
    Normal,
    Stretch,
    Baseline,
    Position { place: Place, safe: bool },
}

/// A `justify-self` value.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JustifySelf {
    Auto,
    Justify(Justify),
}

impl Justify {
    fn engine(self) -> GridAlignment {
        use AlignSelf as A;
        match self {
            Self::Normal => GridAlignment::Standard(A::Normal),
            Self::Stretch => GridAlignment::Standard(A::Stretch),
            Self::Baseline => GridAlignment::Standard(A::Baseline),
            Self::Position { place, safe } => {
                let standard = |a| {
                    if safe {
                        GridAlignment::Safe(a)
                    } else {
                        GridAlignment::Standard(a)
                    }
                };
                match place {
                    Place::Start => standard(A::Start),
                    Place::End => standard(A::End),
                    Place::Center => standard(A::Center),
                    Place::FlexStart => standard(A::FlexStart),
                    Place::FlexEnd => standard(A::FlexEnd),
                    Place::SelfStart => GridAlignment::SelfStart { safe },
                    Place::SelfEnd => GridAlignment::SelfEnd { safe },
                    Place::Left => GridAlignment::Left { safe },
                    Place::Right => GridAlignment::Right { safe },
                }
            }
        }
    }
}

impl Css for Justify {
    fn css(&self) -> String {
        match self {
            Self::Normal => "normal".into(),
            Self::Stretch => "stretch".into(),
            Self::Baseline => "baseline".into(),
            Self::Position { place, safe } => {
                let name = match place {
                    Place::Start => "start",
                    Place::End => "end",
                    Place::Center => "center",
                    Place::FlexStart => "flex-start",
                    Place::FlexEnd => "flex-end",
                    Place::SelfStart => "self-start",
                    Place::SelfEnd => "self-end",
                    Place::Left => "left",
                    Place::Right => "right",
                };
                if *safe {
                    format!("safe {name}")
                } else {
                    name.into()
                }
            }
        }
    }
}

impl JustifySelf {
    fn engine(self) -> GridAlignment {
        match self {
            Self::Auto => GridAlignment::Standard(AlignSelf::Auto),
            Self::Justify(justify) => justify.engine(),
        }
    }
}

impl Css for JustifySelf {
    fn css(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::Justify(justify) => justify.css(),
        }
    }
}

impl Css for GridAutoFlow {
    fn css(&self) -> String {
        let axis = self.axis.css();
        match self.packing {
            GridPacking::Sparse => axis,
            GridPacking::Dense => format!("{axis} dense"),
        }
    }
}

fn item_alignment(align: AlignItems) -> AlignSelf {
    match align {
        AlignItems::Normal => AlignSelf::Normal,
        AlignItems::Stretch => AlignSelf::Stretch,
        AlignItems::Start => AlignSelf::Start,
        AlignItems::End => AlignSelf::End,
        AlignItems::FlexStart => AlignSelf::FlexStart,
        AlignItems::FlexEnd => AlignSelf::FlexEnd,
        AlignItems::Center => AlignSelf::Center,
        AlignItems::Baseline => AlignSelf::Baseline,
        AlignItems::LastBaseline => AlignSelf::LastBaseline,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthMath(pub u8, pub u16);

impl Css for LengthMath {
    fn css(&self) -> String {
        format!("max(2px, {}% + {}px)", self.0, self.1)
    }
}

macro_rules! properties {
    ($(
        $name:ident($ty:ty) $css:literal,
        |$value:ident, $box:ident, $text:ident| $write:block,
        $sample:expr => $expected:literal,
        |$out:ident, $txt:ident| $check:expr;
    )+) => {
        #[derive(Clone, Debug, PartialEq)]
        pub enum Property { $($name($ty),)+ }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Kind { $($name,)+ }

        impl Property {
            pub fn kind(&self) -> Kind {
                match self { $(Self::$name(_) => Kind::$name,)+ }
            }

            pub fn declaration(&self) -> (&'static str, String) {
                match self { $(Self::$name(v) => ($css, v.css()),)+ }
            }

            #[cfg(test)]
            pub fn accepted_by_pinned_browser(&self) -> bool {
                self.kind() != Kind::Clamp
            }

            /// These rows are observed as whole documents: the converter
            /// resolves layout context or refuses it before constructing a box.
            #[cfg(test)]
            pub fn requires_layout_context(&self) -> bool {
                matches!(self.kind(),
                    Kind::Clamp | Kind::LegacyClamp | Kind::LegacyVertical | Kind::LegacyBox
                    | Kind::NamedColumns | Kind::NamedColumn | Kind::NamedColumnEnd
                    | Kind::NamedAreas | Kind::NamedArea | Kind::MathWidth)
            }

            #[cfg(test)]
            pub fn has_engine_projection(&self) -> bool {
                !self.requires_layout_context() && !matches!(self.kind(),
                    Kind::ColumnCount | Kind::ColumnWidth | Kind::Columns | Kind::ColumnFill
                    | Kind::ColumnSpan | Kind::ColumnRule | Kind::BreakBefore | Kind::BreakAfter
                    | Kind::BreakInside | Kind::Orphans | Kind::Widows | Kind::DecorationBreak)
            }

            pub fn apply(&self, box_style: &mut BoxStyle, text_style: &mut TextStyle) {
                match self {
                    $(Self::$name($value) => {
                        let $box = &mut *box_style;
                        let $text = &mut *text_style;
                        $write
                    },)+
                }
            }

            #[cfg(test)]
            pub fn samples() -> Vec<Self> { vec![$(Self::$name($sample),)+] }
        }

        #[cfg(test)]
        mod round_trip {
            use super::*;
            $(
                #[test]
                #[allow(non_snake_case, unused_variables)]
                fn $name() {
                    let property = Property::$name($sample);
                    assert_eq!(property.declaration(), ($css, $expected.to_owned()));
                    let mut b = BoxStyle::default();
                    let mut t = TextStyle::default();
                    property.apply(&mut b, &mut t);
                    let $out = b;
                    let $txt = t;
                    assert!($check, "engine style for {}", $css);
                }
            )+
        }
    };
}

#[cfg(test)]
fn percent(p: i32) -> LengthValue {
    LengthValue::AuthoredPercent(authored(p))
}
#[cfg(test)]
use Extent as E;
#[cfg(test)]
use Size as S;

properties! {
    Display(Display) "display", |v, b, _t| { b.display = *v; },
        Display::Contents => "contents", |b, _t| b.display == Display::Contents;
    Position(Position) "position", |v, b, _t| { b.position = *v; },
        Position::Absolute => "absolute", |b, _t| b.position == Position::Absolute;
    WritingMode(WritingMode) "writing-mode", |v, b, _t| { b.writing.mode = *v; },
        WritingMode::VerticalRl => "vertical-rl", |b, _t| b.writing.mode == WritingMode::VerticalRl;
    Direction(Direction) "direction", |v, b, _t| { b.writing.direction = *v; },
        Direction::Rtl => "rtl", |b, _t| b.writing.direction == Direction::Rtl;
    BoxSizing(BoxSizing) "box-sizing", |v, b, _t| { b.box_sizing = *v; },
        BoxSizing::BorderBox => "border-box", |b, _t| b.box_sizing == BoxSizing::BorderBox;
    Width(Size) "width", |v, b, _t| { b.size[0] = v.engine(); },
        S::Units(129) => "2.015625px", |b, _t| b.size[0] == LengthValue::Px(2.015625);
    Height(Size) "height", |v, b, _t| { b.size[1] = v.engine(); },
        S::Percent(25) => "25%", |b, _t| b.size[1] == percent(25);
    MinWidth(Size) "min-width", |v, b, _t| { b.min_size[0] = v.engine(); },
        S::Px(9) => "9px", |b, _t| b.min_size[0] == LengthValue::Px(9.);
    MinHeight(Size) "min-height", |v, b, _t| { b.min_size[1] = v.engine(); },
        S::Px(11) => "11px", |b, _t| b.min_size[1] == LengthValue::Px(11.);
    MaxWidth(Maximum) "max-width", |v, b, _t| { b.max_size[0] = v.engine(); },
        Maximum::Length(E::Px(20)) => "20px", |b, _t| b.max_size[0] == LengthValue::Px(20.);
    MaxHeight(Maximum) "max-height", |v, b, _t| { b.max_size[1] = v.engine(); },
        Maximum::Length(E::Percent(50)) => "50%", |b, _t| b.max_size[1] == percent(50);
    MarginTop(Length) "margin-top", |v, b, _t| { b.margin[0] = v.engine(); },
        Length::Px(-4) => "-4px", |b, _t| b.margin[0] == LengthValue::Px(-4.);
    MarginRight(Length) "margin-right", |v, b, _t| { b.margin[1] = v.engine(); },
        Length::Auto => "auto", |b, _t| b.margin[1] == LengthValue::Auto;
    MarginBottom(Length) "margin-bottom", |v, b, _t| { b.margin[2] = v.engine(); },
        Length::Px(4) => "4px", |b, _t| b.margin[2] == LengthValue::Px(4.);
    MarginLeft(Length) "margin-left", |v, b, _t| { b.margin[3] = v.engine(); },
        Length::Percent(5) => "5%", |b, _t| b.margin[3] == percent(5);
    PaddingTop(Extent) "padding-top", |v, b, _t| { b.padding[0] = v.engine(); },
        E::Px(5) => "5px", |b, _t| b.padding[0] == LengthValue::Px(5.);
    PaddingRight(Extent) "padding-right", |v, b, _t| { b.padding[1] = v.engine(); },
        E::Px(6) => "6px", |b, _t| b.padding[1] == LengthValue::Px(6.);
    PaddingBottom(Extent) "padding-bottom", |v, b, _t| { b.padding[2] = v.engine(); },
        E::Percent(10) => "10%", |b, _t| b.padding[2] == percent(10);
    PaddingLeft(Extent) "padding-left", |v, b, _t| { b.padding[3] = v.engine(); },
        E::Px(8) => "8px", |b, _t| b.padding[3] == LengthValue::Px(8.);
    BorderTop(Border) "border-top", |v, b, _t| { b.border.top = unit(v.0); },
        Border(2) => "2px solid", |b, _t| b.border.top.raw() == 128;
    BorderRight(Border) "border-right", |v, b, _t| { b.border.right = unit(v.0); },
        Border(3) => "3px solid", |b, _t| b.border.right.raw() == 192;
    BorderBottom(Border) "border-bottom", |v, b, _t| { b.border.bottom = unit(v.0); },
        Border(4) => "4px solid", |b, _t| b.border.bottom.raw() == 256;
    BorderLeft(Border) "border-left", |v, b, _t| { b.border.left = unit(v.0); },
        Border(5) => "5px solid", |b, _t| b.border.left.raw() == 320;
    Top(Length) "top", |v, b, _t| { b.inset[0] = v.engine(); },
        Length::Px(-2) => "-2px", |b, _t| b.inset[0] == LengthValue::Px(-2.);
    Right(Length) "right", |v, b, _t| { b.inset[1] = v.engine(); },
        Length::Px(3) => "3px", |b, _t| b.inset[1] == LengthValue::Px(3.);
    Bottom(Length) "bottom", |v, b, _t| { b.inset[2] = v.engine(); },
        Length::Percent(50) => "50%", |b, _t| b.inset[2] == percent(50);
    Left(Length) "left", |v, b, _t| { b.inset[3] = v.engine(); },
        Length::Px(7) => "7px", |b, _t| b.inset[3] == LengthValue::Px(7.);
    Overflow(Overflow) "overflow", |v, b, _t| { b.overflow = [*v; 2]; },
        Overflow::Hidden => "hidden", |b, _t| b.overflow == [Overflow::Hidden; 2];
    OverflowX(Overflow) "overflow-x", |v, b, _t| { b.overflow[0] = *v; },
        Overflow::Scroll => "scroll", |b, _t| b.overflow[0] == Overflow::Scroll;
    OverflowY(Overflow) "overflow-y", |v, b, _t| { b.overflow[1] = *v; },
        Overflow::Auto => "auto", |b, _t| b.overflow[1] == Overflow::Auto;
    Float(FloatSide) "float", |v, b, _t| { b.float = *v; },
        FloatSide::Left => "left", |b, _t| b.float == FloatSide::Left;
    Clear(ClearSide) "clear", |v, b, _t| { b.clear = *v; },
        ClearSide::Both => "both", |b, _t| b.clear == ClearSide::Both;
    FlexDirection(FlexDirection) "flex-direction", |v, b, _t| { b.flex_direction = *v; },
        FlexDirection::ColumnReverse => "column-reverse", |b, _t| b.flex_direction == FlexDirection::ColumnReverse;
    FlexWrap(FlexWrap) "flex-wrap", |v, b, _t| { b.flex_wrap = *v; },
        FlexWrap::WrapReverse => "wrap-reverse", |b, _t| b.flex_wrap == FlexWrap::WrapReverse;
    FlexGrow(Factor) "flex-grow", |v, b, _t| { b.flex_grow = v.engine(); },
        Factor(2) => "0.5", |b, _t| b.flex_grow == 0.5;
    FlexShrink(Factor) "flex-shrink", |v, b, _t| { b.flex_shrink = v.engine(); },
        Factor(8) => "2", |b, _t| b.flex_shrink == 2.;
    FlexBasis(Size) "flex-basis", |v, b, _t| { b.flex_basis = v.engine(); },
        S::Percent(30) => "30%", |b, _t| b.flex_basis == percent(30);
    Order(i32) "order", |v, b, _t| { b.order = *v; },
        -3 => "-3", |b, _t| b.order == -3;
    JustifyContent(JustifyContent) "justify-content", |v, b, _t| { b.justify_content = *v; },
        JustifyContent::SpaceEvenly => "space-evenly", |b, _t| b.justify_content == JustifyContent::SpaceEvenly;
    AlignItems(AlignItems) "align-items", |v, b, _t| {
        b.align_items = *v;
        b.grid_container.align_items = GridAlignment::Standard(item_alignment(*v));
    }, AlignItems::Baseline => "baseline", |b, _t| b.align_items == AlignItems::Baseline
        && b.grid_container.align_items == GridAlignment::Standard(AlignSelf::Baseline);
    AlignSelf(AlignSelf) "align-self", |v, b, _t| {
        b.align_self = *v;
        b.grid_item.align_self = GridAlignment::Standard(*v);
    }, AlignSelf::Center => "center", |b, _t| b.align_self == AlignSelf::Center
        && b.grid_item.align_self == GridAlignment::Standard(AlignSelf::Center);
    AlignContent(AlignContent) "align-content", |v, b, _t| { b.align_content = *v; },
        AlignContent::SpaceBetween => "space-between", |b, _t| b.align_content == AlignContent::SpaceBetween;
    JustifyItems(Justify) "justify-items", |v, b, _t| { b.grid_container.justify_items = v.engine(); },
        Justify::Position { place: Place::Center, safe: true } => "safe center",
        |b, _t| b.grid_container.justify_items == GridAlignment::Safe(AlignSelf::Center);
    JustifySelf(JustifySelf) "justify-self", |v, b, _t| { b.grid_item.justify_self = v.engine(); },
        JustifySelf::Justify(Justify::Position { place: Place::SelfStart, safe: false }) => "self-start",
        |b, _t| b.grid_item.justify_self == GridAlignment::SelfStart { safe: false };
    ColumnGap(Extent) "column-gap", |v, b, _t| { b.gap[0] = v.engine(); b.column_style_mut().gap = b.gap[0]; },
        E::Px(5) => "5px", |b, _t| b.gap[0] == LengthValue::Px(5.);
    ColumnCount(ColumnCount) "column-count", |v, b, _t| { b.column_style_mut().count = NonZeroU16::new(u16::from(v.0.get())); },
        crate::property::ColumnCount(NonZeroU8::new(3).unwrap()) => "3", |b, _t| b.column_style().count.map(|n| n.get()) == Some(3);
    ColumnWidth(NonZeroU16) "column-width", |v, b, _t| { b.column_style_mut().width = Some(unit(v.get())); },
        NonZeroU16::new(50).unwrap() => "50px", |_b, _t| true;
    Columns(Columns) "columns", |v, b, _t| {
        b.column_style_mut().width = v.0.map(|w| unit(w.get()));
        b.column_style_mut().count = v.1.and_then(|n| NonZeroU16::new(u16::from(n.0.get())));
    },
        crate::property::Columns(NonZeroU16::new(50), None) => "50px", |_b, _t| true;
    ColumnFill(ColumnFill) "column-fill", |v, b, _t| {
        b.column_style_mut().fill = match v {
            ColumnFill::Auto => exact_layout::ColumnFill::Auto,
            ColumnFill::Balance => exact_layout::ColumnFill::Balance,
        };
    },
        ColumnFill::Auto => "auto", |_b, _t| true;
    ColumnSpan(ColumnSpan) "column-span", |v, b, _t| { b.column_style_mut().spans_all = *v == ColumnSpan::All; },
        ColumnSpan::All => "all", |_b, _t| true;
    ColumnRule(ColumnRule) "column-rule", |_v, _b, _t| {},
        crate::property::ColumnRule(NonZeroU8::new(3).unwrap()) => "3px solid black", |_b, _t| true;
    BreakBefore(BreakBetween) "break-before", |v, b, _t| { b.column_style_mut().breaks[0] = v.engine(); },
        BreakBetween::Column => "column", |_b, _t| true;
    BreakAfter(BreakBetween) "break-after", |v, b, _t| { b.column_style_mut().breaks[1] = v.engine(); },
        BreakBetween::Avoid => "avoid", |_b, _t| true;
    BreakInside(BreakInside) "break-inside", |v, b, _t| { b.column_style_mut().avoid_inside = *v != BreakInside::Auto; },
        BreakInside::AvoidColumn => "avoid-column", |b, _t| b.column_style().avoid_inside;
    Orphans(ColumnCount) "orphans", |v, _b, t| { t.orphans = exact_layout::LineCount(v.0); },
        crate::property::ColumnCount(NonZeroU8::new(2).unwrap()) => "2", |_b, t| t.orphans.0.get() == 2;
    Widows(ColumnCount) "widows", |v, _b, t| { t.widows = exact_layout::LineCount(v.0); },
        crate::property::ColumnCount(NonZeroU8::new(3).unwrap()) => "3", |_b, t| t.widows.0.get() == 3;
    DecorationBreak(DecorationBreak) "box-decoration-break", |v, b, _t| { b.column_style_mut().clone_decorations = *v == DecorationBreak::Clone; },
        DecorationBreak::Clone => "clone", |_b, _t| true;
    RowGap(Extent) "row-gap", |v, b, _t| { b.gap[1] = v.engine(); },
        E::Percent(6) => "6%", |b, _t| b.gap[1] == percent(6);
    AspectRatio(Ratio) "aspect-ratio", |v, b, _t| {
        b.aspect_ratio = Some(AspectRatio::new(f32::from(v.0.get()), f32::from(v.1.get())));
    }, Ratio::new(3, 2) => "3 / 2", |b, _t| b.aspect_ratio == Some(AspectRatio::new(3., 2.));
    GridColumns(Template) "grid-template-columns", |v, b, _t| { v.write(b, 0); },
        Template::Repeat {
            before: vec![Track::fixed(10)],
            count: NonZeroU8::new(2).unwrap(),
            tracks: NonEmpty::one(Track::MinMax(Floor::MinContent, Breadth::fr(1))),
            after: vec![Track::FitContent(E::Px(17))],
        } => "10px repeat(2, minmax(min-content, 1fr)) fit-content(17px)",
        |b, _t| b.grid.columns == vec![
            GridTrackSize::Length(LengthValue::Px(10.)),
            GridTrackSize::MinMax(Box::new((GridTrackSize::MinContent, GridTrackSize::Fr(1.)))),
            GridTrackSize::MinMax(Box::new((GridTrackSize::MinContent, GridTrackSize::Fr(1.)))),
            GridTrackSize::FitContent(LengthValue::Px(17.)),
        ] && b.grid_container.auto_repeat[0].is_none();
    GridRows(Template) "grid-template-rows", |v, b, _t| { v.write(b, 1); },
        Template::AutoRepeat {
            before: vec![E::Px(10)],
            fit: true,
            tracks: NonEmpty::one(E::Px(20)),
            after: vec![E::Px(30)],
        } => "10px repeat(auto-fit, 20px) 30px",
        |b, _t| b.grid.rows == vec![
            GridTrackSize::Length(LengthValue::Px(10.)),
            GridTrackSize::Length(LengthValue::Px(30.)),
        ] && b.grid_container.auto_repeat[1] == Some(GridAutoRepeat {
            at: 1, tracks: vec![GridTrackSize::Length(LengthValue::Px(20.))], fit: true,
        });
    GridAutoColumns(NonEmpty<Track>) "grid-auto-columns", |v, b, _t| {
        b.grid_container.auto_tracks[0] = v.items().into_iter().map(Track::engine).collect();
    }, NonEmpty::one(Track::fixed(17)) => "17px",
        |b, _t| b.grid_container.auto_tracks[0] == vec![GridTrackSize::Length(LengthValue::Px(17.))];
    GridAutoRows(NonEmpty<Track>) "grid-auto-rows", |v, b, _t| {
        b.grid_container.auto_tracks[1] = v.items().into_iter().map(Track::engine).collect();
    }, NonEmpty(Track::Breadth(Breadth::MAX_CONTENT), vec![Track::Breadth(Breadth::AUTO)]) => "max-content auto",
        |b, _t| b.grid_container.auto_tracks[1] == vec![GridTrackSize::MaxContent, GridTrackSize::Auto];
    GridAutoFlow(GridAutoFlow) "grid-auto-flow", |v, b, _t| { b.grid_container.auto_flow = *v; },
        GridAutoFlow { axis: GridFlowAxis::Column, packing: GridPacking::Dense } => "column dense",
        |b, _t| b.grid_container.auto_flow == GridAutoFlow { axis: GridFlowAxis::Column, packing: GridPacking::Dense };
    GridColumnStart(Line) "grid-column-start", |v, b, _t| { b.grid_item.placement[0][0] = v.engine(); },
        Line::line(2) => "2", |b, _t| b.grid_item.placement[0][0] == GridLine::Line(2);
    GridColumnEnd(Line) "grid-column-end", |v, b, _t| { b.grid_item.placement[0][1] = v.engine(); },
        Line::span(2) => "span 2", |b, _t| b.grid_item.placement[0][1] == GridLine::Span(2);
    GridRowStart(Line) "grid-row-start", |v, b, _t| { b.grid_item.placement[1][0] = v.engine(); },
        Line::line(-2) => "-2", |b, _t| b.grid_item.placement[1][0] == GridLine::Line(-2);
    GridRowEnd(Line) "grid-row-end", |v, b, _t| { b.grid_item.placement[1][1] = v.engine(); },
        Line::line(4) => "4", |b, _t| b.grid_item.placement[1][1] == GridLine::Line(4);
    Clamp(NonZeroU8) "line-clamp", |_v, _b, _t| {},
        NonZeroU8::new(2).unwrap() => "2", |_b, _t| true;
    LegacyClamp(NonZeroU8) "-webkit-line-clamp", |_v, _b, _t| {},
        NonZeroU8::new(2).unwrap() => "2", |_b, _t| true;
    LegacyVertical(&'static str) "-webkit-box-orient", |_v, _b, _t| {},
        "vertical" => "vertical", |_b, _t| true;
    LegacyBox(&'static str) "display", |_v, _b, _t| {},
        "-webkit-box" => "-webkit-box", |_b, _t| true;
    NamedColumns(&'static str) "grid-template-columns", |_v, _b, _t| {},
        "[edge] 24px [middle] 60px" => "[edge] 24px [middle] 60px", |_b, _t| true;
    NamedColumn(&'static str) "grid-column-start", |_v, _b, _t| {},
        "middle" => "middle", |_b, _t| true;
    NamedColumnEnd(&'static str) "grid-column-end", |_v, _b, _t| {},
        "middle" => "middle", |_b, _t| true;
    NamedAreas(&'static str) "grid-template-areas", |_v, _b, _t| {},
        "'a a b' 'c . b'" => "'a a b' 'c . b'", |_b, _t| true;
    NamedArea(&'static str) "grid-area", |_v, _b, _t| {},
        "a" => "a", |_b, _t| true;
    MathWidth(LengthMath) "width", |_v, _b, _t| {},
        LengthMath(19, 7) => "max(2px, 19% + 7px)", |_b, _t| true;
    FontSize(u16) "font-size", |v, _b, t| { t.font.size = f32::from(*v); },
        15 => "15px", |_b, t| t.font.size == 15.;
    LineHeight(u16) "line-height", |v, _b, t| { t.line_height = Some(unit(*v)); },
        21 => "21px", |_b, t| t.line_height == Some(unit(21));
    WhiteSpace(WhiteSpace) "white-space", |v, _b, t| { t.white_space = *v; },
        WhiteSpace::PreWrap => "pre-wrap", |_b, t| t.white_space == WhiteSpace::PreWrap;
    TextAlign(TextAlign) "text-align", |v, _b, t| { t.text_align = *v; },
        TextAlign::Center => "center", |_b, t| t.text_align == TextAlign::Center;
    OverflowWrap(OverflowWrap) "overflow-wrap", |v, _b, t| { t.overflow_wrap = *v; },
        OverflowWrap::Anywhere => "anywhere", |_b, t| t.overflow_wrap == OverflowWrap::Anywhere;
    WordBreak(WordBreak) "word-break", |v, _b, t| { t.word_break = *v; },
        WordBreak::BreakAll => "break-all", |_b, t| t.word_break == WordBreak::BreakAll;
    VerticalAlign(Vertical) "vertical-align", |v, _b, t| { t.vertical_align = v.engine(); },
        Vertical::TextTop => "text-top", |_b, t| t.vertical_align == VerticalAlign::TextTop;
    TextWrap(TextWrap) "text-wrap", |v, _b, t| { t.text_wrap = *v; },
        TextWrap::Balance => "balance", |_b, t| t.text_wrap == TextWrap::Balance;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border(pub u16);

impl Css for Border {
    fn css(&self) -> String {
        format!("{}px solid", self.0)
    }
}

fn smaller(n: i32) -> impl Iterator<Item = i32> {
    let choices = [0, n.signum(), 2 * n.signum(), n / 2];
    choices
        .into_iter()
        .enumerate()
        .filter_map(move |(i, value)| {
            (value.unsigned_abs() < n.unsigned_abs() && !choices[..i].contains(&value))
                .then_some(value)
        })
}

impl Property {
    /// The authored percentage of a length declaration, if it is one.
    pub fn percentage(&self) -> Option<i32> {
        let size = |v: &Size| match v {
            Size::Percent(p) => Some(i32::from(*p)),
            _ => None,
        };
        let extent = |v: &Extent| match v {
            Extent::Percent(p) => Some(i32::from(*p)),
            _ => None,
        };
        let length = |v: &Length| match v {
            Length::Percent(p) => Some(i32::from(*p)),
            _ => None,
        };
        match self {
            Self::Width(v)
            | Self::Height(v)
            | Self::MinWidth(v)
            | Self::MinHeight(v)
            | Self::FlexBasis(v) => size(v),
            Self::MaxWidth(Maximum::Length(v)) | Self::MaxHeight(Maximum::Length(v)) => extent(v),
            Self::PaddingTop(v)
            | Self::PaddingRight(v)
            | Self::PaddingBottom(v)
            | Self::PaddingLeft(v) => extent(v),
            Self::ColumnGap(v) | Self::RowGap(v) => extent(v),
            Self::MarginTop(v)
            | Self::MarginRight(v)
            | Self::MarginBottom(v)
            | Self::MarginLeft(v) => length(v),
            Self::Top(v) | Self::Right(v) | Self::Bottom(v) | Self::Left(v) => length(v),
            _ => None,
        }
    }

    pub fn simpler(&self) -> Vec<Self> {
        use Property::*;
        macro_rules! shrink {
            ($($name:ident),+) => {
                match *self {
                    $($name(value) => return value.simpler().into_iter().map($name).collect(),)+
                    _ => (),
                }
            };
        }
        shrink! {
            Width, Height, MinWidth, MinHeight, MarginTop, MarginRight, MarginBottom, MarginLeft,
            PaddingTop, PaddingRight, PaddingBottom, PaddingLeft, Top, Right, Bottom, Left,
            ColumnGap, RowGap, FlexBasis
        }
        let numeric = |n: u16, build: fn(u16) -> Self| {
            [0, 1, n / 2]
                .into_iter()
                .filter(|&value| value < n)
                .map(build)
                .collect()
        };
        let factors = |n: Factor, build: fn(Factor) -> Self| {
            [0, 2, 4]
                .into_iter()
                .filter(|&value| value < n.0)
                .map(|value| build(Factor(value)))
                .collect()
        };
        let line = |line: Line, build: fn(Line) -> Self| match line {
            Line::Line(n) => {
                let n = n.get();
                [n.signum(), n.signum() * 2]
                    .into_iter()
                    .filter(|value| value.unsigned_abs() < n.unsigned_abs())
                    .map(|value| build(Line::line(value)))
                    .collect()
            }
            Line::Span(n) => [1, 2]
                .into_iter()
                .filter(|&span| span < n.get())
                .map(|span| build(Line::span(span)))
                .collect(),
            Line::Auto => vec![],
        };
        let one = Template::tracks(vec![Track::fixed(1)]);
        let one_track = NonEmpty::one(Track::fixed(1));
        match *self {
            MaxWidth(Maximum::Length(v)) => v
                .simpler()
                .into_iter()
                .map(|v| MaxWidth(Maximum::Length(v)))
                .collect(),
            MaxHeight(Maximum::Length(v)) => v
                .simpler()
                .into_iter()
                .map(|v| MaxHeight(Maximum::Length(v)))
                .collect(),
            BorderTop(Border(n)) => numeric(n, |n| BorderTop(Border(n))),
            BorderRight(Border(n)) => numeric(n, |n| BorderRight(Border(n))),
            BorderBottom(Border(n)) => numeric(n, |n| BorderBottom(Border(n))),
            BorderLeft(Border(n)) => numeric(n, |n| BorderLeft(Border(n))),
            FlexGrow(n) => factors(n, FlexGrow),
            FlexShrink(n) => factors(n, FlexShrink),
            Order(n) => [0, n.signum()]
                .into_iter()
                .filter(|value| value.unsigned_abs() < n.unsigned_abs())
                .map(Order)
                .collect(),
            AspectRatio(Ratio(w, h)) => [[1, 1], [w.get(), 1], [1, h.get()]]
                .into_iter()
                .map(|[w, h]| Ratio::new(w, h))
                .filter(|ratio| *ratio != Ratio(w, h))
                .map(AspectRatio)
                .collect(),
            FontSize(n) => numeric(n, FontSize),
            LineHeight(n) => numeric(n, LineHeight),
            GridColumns(ref v) if *v != one => vec![GridColumns(one)],
            GridRows(ref v) if *v != one => vec![GridRows(one)],
            GridAutoColumns(ref v) if *v != one_track => vec![GridAutoColumns(one_track)],
            GridAutoRows(ref v) if *v != one_track => vec![GridAutoRows(one_track)],
            GridColumnStart(v) => line(v, GridColumnStart),
            GridColumnEnd(v) => line(v, GridColumnEnd),
            GridRowStart(v) => line(v, GridRowStart),
            GridRowEnd(v) => line(v, GridRowEnd),
            _ => vec![],
        }
    }
}

impl Property {
    /// Whether the declaration holds a percentage whose fraction of one is
    /// not a binary fraction.
    pub fn inexact_percent(&self) -> bool {
        use Property::*;
        let tracks = |tracks: Vec<Track>| {
            tracks
                .into_iter()
                .flat_map(Track::lengths)
                .any(Extent::inexact_percent)
        };
        match self {
            Width(v) | Height(v) | MinWidth(v) | MinHeight(v) | FlexBasis(v) => v.inexact_percent(),
            MarginTop(v) | MarginRight(v) | MarginBottom(v) | MarginLeft(v) | Top(v) | Right(v)
            | Bottom(v) | Left(v) => v.inexact_percent(),
            PaddingTop(v) | PaddingRight(v) | PaddingBottom(v) | PaddingLeft(v) | ColumnGap(v)
            | RowGap(v) => v.inexact_percent(),
            MaxWidth(Maximum::Length(v)) | MaxHeight(Maximum::Length(v)) => v.inexact_percent(),
            GridColumns(t) | GridRows(t) => t.lengths().into_iter().any(Extent::inexact_percent),
            GridAutoColumns(t) | GridAutoRows(t) => tracks(t.items()),
            _ => false,
        }
    }
}
