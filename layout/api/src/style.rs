//! Computed values and the tree read between mutation turns.
use crate::{
    shaper::{FeatureSetId, FontId, Lang},
    types::*,
    AspectRatio, AuthoredPercentage,
};
use exact_layout_unit::*;

macro_rules! keywords {
    ($($name:ident { $first:ident $(, $rest:ident)* });+ $(;)?) => {
        $(
            #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
            pub enum $name {
                #[default]
                $first,
                $($rest),*
            }
        )+
    };
}
keywords! {
    Display { Inline, None, Block, InlineBlock, Flex, InlineFlex, Grid, InlineGrid, Table, TableRow, TableCell, Contents };
    BoxSizing { ContentBox, BorderBox };
    Position { Static, Relative, Absolute, Fixed, Sticky };
    FlexDirection { Row, RowReverse, Column, ColumnReverse };
    FlexWrap { Nowrap, Wrap, WrapReverse };
    JustifyContent { Normal, FlexStart, FlexEnd, Start, End, Center, SpaceBetween, SpaceAround, SpaceEvenly, Stretch };
    AlignItems { Normal, Stretch, Start, End, FlexStart, FlexEnd, Center, Baseline };
    AlignSelf { Auto, Normal, Stretch, Start, End, FlexStart, FlexEnd, Center, Baseline };
    AlignContent { Normal, Stretch, Start, End, FlexStart, FlexEnd, Center, SpaceBetween, SpaceAround, SpaceEvenly, Baseline };
    Overflow { Visible, Hidden, Clip, Scroll, Auto };
    FloatSide { None, Left, Right, InlineStart, InlineEnd };
    ClearSide { None, Left, Right, Both, InlineStart, InlineEnd };
    WhiteSpace { Normal, Nowrap, Pre, PreWrap, PreLine, BreakSpaces };
    LineBreak { Auto, Loose, Normal, Strict, Anywhere };
    WordBreak { Normal, BreakAll, KeepAll, BreakWord };
    OverflowWrap { Normal, BreakWord, Anywhere };
    TextWrap { Wrap, Nowrap, Balance };
    TextAlign { Start, End, Left, Right, Center, Justify };
    UnicodeBidi { Normal, Embed, Isolate, BidiOverride, IsolateOverride, Plaintext }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CalcId(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum LengthValue {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
    AuthoredPercent(AuthoredPercentage),
    Calc(CalcId),
}
impl LengthValue {
    fn has_nan(self, calc: &CalcTable) -> bool {
        match self {
            Self::Auto => false,
            Self::Px(n) | Self::Percent(n) => n.is_nan(),
            Self::AuthoredPercent(_) => false,
            Self::Calc(id) => calc.get(id).has_nan(),
        }
    }
    pub fn is_percentage(self) -> bool {
        matches!(self, Self::Percent(_) | Self::AuthoredPercent(_))
    }
    /// A percentage, or a `calc()` whose only term is one: CSS Values 4
    /// §10.10 simplifies `calc(p%)` to `p%`, so both take one path.
    pub fn is_percentage_in(self, calc: &CalcTable) -> bool {
        match self {
            Self::Calc(id) => {
                let e = calc.get(id);
                e.px == 0. && e.reads_basis()
            }
            other => other.is_percentage(),
        }
    }
}

/// Resolve an authored length once. Indefiniteness is separate from an invalid value.
pub fn resolve_length(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<Option<LayoutUnit>, UnitDiagnostic> {
    let px = match value {
        LengthValue::Auto => return Ok(None),
        LengthValue::Px(px) => f64::from(px),
        // A programmatic fraction that is not finite is refused whether or
        // not the basis is definite, in either representation.
        LengthValue::Percent(p) => {
            if !p.is_finite() {
                return Err(UnitDiagnostic::NanInput);
            }
            let Some(basis) = basis else { return Ok(None) };
            percent_px(basis, p)
        }
        LengthValue::AuthoredPercent(p) => return Ok(basis.map(|basis| p.against(basis))),
        LengthValue::Calc(id) => {
            let expr = calc.get(id);
            if expr.has_nan() || expr.fraction.is_infinite() {
                // A comparison's entry is marked by an infinite fraction;
                // every comparison the table holds reads its basis.
                let Some(compare) = calc.compare else {
                    return Err(UnitDiagnostic::NanInput);
                };
                let Some(basis) = basis else { return Ok(None) };
                compare(calc, id, basis)
            } else {
                let basis = if !expr.reads_basis() {
                    LayoutUnit::ZERO
                } else {
                    let Some(basis) = basis else { return Ok(None) };
                    basis
                };
                expr.at(basis)
            }
        }
    };
    LayoutUnit::saturating_from_f64(px, Rounding::Trunc).map(Some)
}

/// Resolve each length against its own axis basis.
pub fn resolve_lengths<const N: usize>(
    values: [LengthValue; N],
    bases: [Option<LayoutUnit>; N],
    calc: &CalcTable,
) -> Result<[Option<LayoutUnit>; N], UnitDiagnostic> {
    let mut resolved = [None; N];
    for i in 0..N {
        resolved[i] = resolve_length(values[i], bases[i], calc)?;
    }
    Ok(resolved)
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum VerticalAlign {
    #[default]
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    Length(LengthValue),
}

/// A `calc()` length: pixels, a programmatic binary fraction of the basis
/// and an authored decimal percentage of it, summed against the typed basis
/// and rounded once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CalcExpression {
    pub px: f64,
    pub fraction: f64,
    pub percent: AuthoredPercentage,
}
impl CalcExpression {
    /// Pixels. Scaling by 64 is exact, so a sum without a percentage term
    /// equals `px + fraction * basis`.
    pub fn at(self, basis: LayoutUnit) -> f64 {
        let raw =
            self.px * 64. + self.fraction * f64::from(basis.raw()) + self.percent.raw_units(basis);
        raw / 64.
    }
    pub fn reads_basis(&self) -> bool {
        self.fraction != 0. || !self.percent.is_zero()
    }
    pub(crate) fn has_nan(self) -> bool {
        self.px.is_nan() || self.fraction.is_nan()
    }
}
/// The pixels of a comparison entry against a basis, not a number for any
/// other entry (`calculation.rs`).
pub(crate) type Compare = fn(&CalcTable, CalcId, LayoutUnit) -> f64;
#[derive(Default, Debug)]
pub struct CalcTable {
    pub(crate) expressions: Vec<CalcExpression>,
    /// Set only when a comparison is inserted, so a table without one links
    /// no comparison evaluator.
    pub(crate) compare: Option<Compare>,
}
impl CalcTable {
    /// Store a linear expression. One whose fraction is not finite is stored
    /// as not a number, refused as any is: an infinite fraction marks a
    /// comparison's entry, which only `insert_value` writes.
    pub fn insert(&mut self, mut expression: CalcExpression) -> CalcId {
        if expression.fraction.is_infinite() {
            expression.px = f64::NAN;
        }
        let id = CalcId(
            self.expressions
                .len()
                .try_into()
                .expect("calc table exhausted"),
        );
        self.expressions.push(expression);
        id
    }
    pub fn get(&self, id: CalcId) -> &CalcExpression {
        &self.expressions[id.0 as usize]
    }
    pub fn resolve(
        &self,
        id: CalcId,
        basis: LayoutUnit,
        round: Rounding,
    ) -> Result<LayoutUnit, UnitDiagnostic> {
        let expr = self.get(id);
        let px = match self.compare {
            Some(compare) if expr.fraction.is_infinite() => compare(self, id, basis),
            _ => expr.at(basis),
        };
        eval_calc_f64(px, round)
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub enum GridTrackSize {
    #[default]
    Auto,
    MinContent,
    MaxContent,
    Length(LengthValue),
    Fr(f32),
    MinMax(Box<(GridTrackSize, GridTrackSize)>),
    FitContent(LengthValue),
    MinLength([LengthValue; 2]),
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridStyle {
    pub columns: Vec<GridTrackSize>,
    pub rows: Vec<GridTrackSize>,
}
keywords! {
    GridFlowAxis { Row, Column };
    GridPacking { Sparse, Dense };
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridAutoFlow {
    pub axis: GridFlowAxis,
    pub packing: GridPacking,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridLine {
    #[default]
    Auto,
    /// CSS grid lines are one-based. Negative lines count from the explicit end.
    Line(i32),
    Span(u32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridAlignment {
    Standard(AlignSelf),
    Safe(AlignSelf),
    SelfStart { safe: bool },
    SelfEnd { safe: bool },
    Left { safe: bool },
    Right { safe: bool },
}
impl Default for GridAlignment {
    fn default() -> Self {
        Self::Standard(AlignSelf::Auto)
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridContainerStyle {
    pub auto_flow: GridAutoFlow,
    /// Implicit track patterns for the inline and block axes.
    pub auto_tracks: [Vec<GridTrackSize>; 2],
    pub auto_repeat: [Option<GridAutoRepeat>; 2],
    pub justify_items: GridAlignment,
    pub align_items: GridAlignment,
}
#[derive(Clone, Debug, PartialEq)]
pub struct GridAutoRepeat {
    /// Index in the fixed template where the repeat is inserted.
    pub at: usize,
    pub tracks: Vec<GridTrackSize>,
    pub fit: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridItemStyle {
    /// Start and end lines for the inline and block axes.
    pub placement: [[GridLine; 2]; 2],
    pub justify_self: GridAlignment,
    pub align_self: GridAlignment,
}
#[derive(Clone, Debug, PartialEq)]
pub struct BoxStyle {
    pub display: Display,
    pub writing: Writing,
    pub box_sizing: BoxSizing,
    pub leaf_sizing: crate::LeafSizing,
    pub position: Position,
    pub size: [LengthValue; 2],
    pub min_size: [LengthValue; 2],
    pub max_size: [LengthValue; 2],
    pub margin: [LengthValue; 4],
    pub padding: [LengthValue; 4],
    pub border: LayoutSides,
    pub inset: [LengthValue; 4],
    pub float: FloatSide,
    pub clear: ClearSide,
    pub overflow: [Overflow; 2],
    /// Physical gutter thickness posted by the host. Overlay bars reserve zero.
    pub scrollbar_gutter: LayoutSides,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: LengthValue,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub align_content: AlignContent,
    pub gap: [LengthValue; 2],
    /// Multi-column and break properties: none for a box that declares
    /// none, so a tree without columns holds one empty pointer a box.
    pub columns: Option<Box<ColumnStyle>>,
    pub order: i32,
    pub aspect_ratio: Option<AspectRatio>,
    /// The authored ratio with `auto` relates content-box dimensions.
    pub aspect_ratio_content_box: bool,
    pub grid: GridStyle,
    pub grid_container: GridContainerStyle,
    pub grid_item: GridItemStyle,
    /// Reads discovered when resolving keywords, transferred sizes and viewport units.
    pub resolved_deps: SubtreeDeps,
}
impl Default for BoxStyle {
    fn default() -> Self {
        Self {
            display: Display::default(),
            writing: Writing::default(),
            box_sizing: BoxSizing::default(),
            leaf_sizing: Default::default(),
            position: Position::default(),
            size: [LengthValue::Auto; 2],
            min_size: [LengthValue::Auto; 2],
            max_size: [LengthValue::Auto; 2],
            margin: [LengthValue::Px(0.); 4],
            padding: [LengthValue::Px(0.); 4],
            border: LayoutSides::default(),
            inset: [LengthValue::Auto; 4],
            float: FloatSide::None,
            clear: ClearSide::None,
            overflow: [Overflow::Visible; 2],
            scrollbar_gutter: LayoutSides::default(),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Nowrap,
            flex_grow: 0.,
            flex_shrink: 1.,
            flex_basis: LengthValue::Auto,
            justify_content: JustifyContent::Normal,
            align_items: AlignItems::Normal,
            align_self: AlignSelf::Auto,
            align_content: AlignContent::Normal,
            gap: [LengthValue::Px(0.); 2],
            columns: None,
            order: 0,
            aspect_ratio: None,
            aspect_ratio_content_box: false,
            grid: GridStyle::default(),
            grid_container: GridContainerStyle::default(),
            grid_item: GridItemStyle::default(),
            resolved_deps: SubtreeDeps::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnFill {
    Auto,
    #[default]
    Balance,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnStyle {
    pub count: Option<std::num::NonZeroU16>,
    pub width: Option<LayoutUnit>,
    pub gap: LengthValue,
    pub fill: ColumnFill,
    pub spans_all: bool,
    pub avoid_inside: bool,
    /// In-flow column boundaries in block-start, block-end order.
    pub breaks: [ColumnBreak; 2],
    /// `box-decoration-break: clone`: each piece of the box draws its own
    /// decorations. The cutter implements `slice` only and refuses a
    /// cloned box it cuts.
    pub clone_decorations: bool,
}

impl ColumnStyle {
    pub const INITIAL: Self = Self {
        count: None,
        width: None,
        gap: LengthValue::Auto,
        fill: ColumnFill::Balance,
        spans_all: false,
        avoid_inside: false,
        breaks: [ColumnBreak::Auto; 2],
        clone_decorations: false,
    };
}

impl Default for ColumnStyle {
    fn default() -> Self {
        Self::INITIAL
    }
}

impl BoxStyle {
    /// The box's column and break properties, initial where it declares none.
    pub fn column_style(&self) -> &ColumnStyle {
        self.columns.as_deref().unwrap_or(&ColumnStyle::INITIAL)
    }
    /// The box's column and break properties to write.
    pub fn column_style_mut(&mut self) -> &mut ColumnStyle {
        self.columns.get_or_insert_with(Default::default)
    }
    pub fn establishes_columns(&self) -> bool {
        self.columns
            .as_deref()
            .is_some_and(|c| c.count.is_some() || c.width.is_some())
            && matches!(self.display, Display::Block | Display::InlineBlock)
            && !self.leaf_sizing.is_replaced()
    }
}
impl BoxStyle {
    pub fn ratio_box_sizing(&self) -> BoxSizing {
        if self.aspect_ratio_content_box {
            BoxSizing::ContentBox
        } else {
            self.box_sizing
        }
    }

    pub fn dependencies(&self, calc: &CalcTable) -> SubtreeDeps {
        let mut deps = self.resolved_deps;
        let mut read = |axis: usize, length: LengthValue| {
            deps.nan_lengths += u64::from(length.has_nan(calc));
            match length {
                value if value.is_percentage() => deps.percentage[axis] += 1,
                LengthValue::Calc(id) if calc.get(id).reads_basis() => deps.calc[axis] += 1,
                _ => (),
            }
        };
        for axis in 0..2 {
            for pair in [self.size, self.min_size, self.max_size, self.gap] {
                read(axis, pair[axis])
            }
        }
        // Insets are physical top, right, bottom, left. Percentage keys are logical.
        for (i, inset) in self.inset.into_iter().enumerate() {
            let physical_y = i % 2 == 0;
            let block = if self.writing.mode == WritingMode::HorizontalTb {
                physical_y
            } else {
                !physical_y
            };
            read(usize::from(block), inset);
        }
        for side in self.margin.into_iter().chain(self.padding) {
            read(0, side)
        }
        read(
            usize::from(matches!(
                self.flex_direction,
                FlexDirection::Column | FlexDirection::ColumnReverse
            )),
            self.flex_basis,
        );
        for (axis, tracks) in [&self.grid.columns, &self.grid.rows]
            .into_iter()
            .enumerate()
        {
            let mut stack: Vec<_> = tracks
                .iter()
                .chain(&self.grid_container.auto_tracks[axis])
                .chain(
                    self.grid_container.auto_repeat[axis]
                        .iter()
                        .flat_map(|r| &r.tracks),
                )
                .collect();
            while let Some(track) = stack.pop() {
                match track {
                    GridTrackSize::Length(l) | GridTrackSize::FitContent(l) => read(axis, *l),
                    GridTrackSize::MinLength(values) => {
                        for &value in values {
                            read(axis, value);
                        }
                    }
                    GridTrackSize::MinMax(pair) => {
                        stack.push(&pair.0);
                        stack.push(&pair.1)
                    }
                    _ => {}
                }
            }
        }
        deps.available_block += u64::from(deps.percentage[1] + deps.calc[1] > 0);
        deps.clearance += u64::from(self.clear != ClearSide::None);
        deps
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FontStyle {
    pub font: FontId,
    pub size: f32,
    pub weight: u16,
    pub features: FeatureSetId,
}
impl Default for FontStyle {
    fn default() -> Self {
        Self {
            font: FontId(0),
            size: 16.,
            weight: 400,
            features: FeatureSetId(0),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextStyle {
    pub font: FontStyle,
    pub lang: Lang,
    pub white_space: WhiteSpace,
    pub line_break: LineBreak,
    pub word_break: WordBreak,
    pub overflow_wrap: OverflowWrap,
    pub text_wrap: TextWrap,
    pub text_align: TextAlign,
    pub vertical_align: VerticalAlign,
    pub unicode_bidi: UnicodeBidi,
    pub letter_spacing: LayoutUnit,
    pub word_spacing: LayoutUnit,
    pub line_height: Option<LayoutUnit>,
    /// The fewest lines a paragraph's fragment keeps before and after a
    /// break (CSS Fragmentation 3 §3.3); inherited, initially two.
    pub orphans: LineCount,
    pub widows: LineCount,
}
/// A count of line boxes, at least one; the initial value is two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineCount(pub std::num::NonZeroU8);
impl Default for LineCount {
    fn default() -> Self {
        Self(std::num::NonZeroU8::new(2).unwrap())
    }
}
pub trait LayoutTree {
    fn children(&self, node: NodeKey) -> &[NodeKey];
    fn parent(&self, node: NodeKey) -> Option<NodeKey>;
    fn style(&self, node: NodeKey) -> &BoxStyle;
    fn has_measured_leaf(&self, node: NodeKey) -> bool;
    fn text_style(&self, node: NodeKey) -> &TextStyle;
    fn text(&self, node: NodeKey) -> &str;
    fn epoch(&self, node: NodeKey) -> Epoch;
    fn deps(&self, node: NodeKey) -> &SubtreeDeps;
    fn calc_table(&self) -> &CalcTable;
}
/// Source-order principal box children for flex and grid item discovery.
/// A node's own text comes before its children: the container's own text and
/// a `display: contents` wrapper's text each yield the owner's anonymous text
/// key (`NodeKey::anonymous_text`), unless the text is collapsible white
/// space only.
pub struct BoxChildren(Vec<(NodeKey, usize)>);
impl BoxChildren {
    pub fn new(node: NodeKey) -> Self {
        Self(vec![(node, 0)])
    }
    /// Advance over at most one tree edge, including display:contents ancestors.
    pub fn step(&mut self, tree: &dyn LayoutTree) -> Option<Option<NodeKey>> {
        let (parent, i) = self.0.last_mut()?;
        let parent = *parent;
        if *i == 0 {
            *i = 1;
            return Some(rendered_text(tree, parent).then(|| parent.anonymous_text()));
        }
        let Some(&child) = tree.children(parent).get(*i - 1) else {
            self.0.pop();
            return Some(None);
        };
        *i += 1;
        match tree.style(child).display {
            Display::None => Some(None),
            Display::Contents => {
                self.0.push((child, 0));
                Some(None)
            }
            _ => Some(Some(child)),
        }
    }
}

/// Whether a node's own text generates a box: text that is not only white
/// space the node's `white-space` collapses away (CSS Text 3 §4.1.1).
pub fn rendered_text(tree: &dyn LayoutTree, node: NodeKey) -> bool {
    let text = tree.text(node);
    let collapses = matches!(
        tree.text_style(node).white_space,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    );
    let blank = |c: char| {
        matches!(c, ' ' | '\t' | '\u{c}' | '\r')
            || (c == '\n' && tree.text_style(node).white_space != WhiteSpace::PreLine)
    };
    !text.is_empty() && !(collapses && text.chars().all(blank))
}

struct TreeNode {
    parent: Option<NodeKey>,
    children: Vec<NodeKey>,
    style: BoxStyle,
    text_style: TextStyle,
    text: String,
    epoch: Epoch,
    deps: SubtreeDeps,
    /// The style of the node's anonymous text box.
    anonymous: Box<BoxStyle>,
}
fn anonymous_style(style: &BoxStyle) -> Box<BoxStyle> {
    Box::new(BoxStyle {
        display: Display::Block,
        writing: style.writing,
        ..BoxStyle::default()
    })
}
#[derive(Default)]
pub struct SimpleTree {
    /// The dependencies of every anonymous text box: none.
    anonymous_deps: SubtreeDeps,
    pub(crate) leaves: Option<Box<dyn crate::leaf::LeafTable>>,
    slots: Vec<(u32, Option<TreeNode>)>,
    free: Vec<u32>,
    pub(crate) removed: Option<Vec<NodeKey>>,
    turn: Epoch,
    pub calc: CalcTable,
}
impl SimpleTree {
    pub fn begin_turn(&mut self) -> Epoch {
        self.turn = Epoch(self.turn.0.checked_add(1).expect("turn counter exhausted"));
        self.turn
    }
    fn node(&self, key: NodeKey) -> &TreeNode {
        let (generation, n) = &self.slots[key.index as usize];
        assert_eq!(*generation, key.owner().generation);
        n.as_ref().expect("removed node")
    }
    fn node_mut(&mut self, key: NodeKey) -> &mut TreeNode {
        let (generation, n) = &mut self.slots[key.index as usize];
        assert_eq!(*generation, key.generation);
        n.as_mut().expect("removed node")
    }
    /// Whether the node is in the tree; an anonymous text key is while its
    /// owner is.
    pub fn contains(&self, key: NodeKey) -> bool {
        self.slots
            .get(key.index as usize)
            .is_some_and(|(g, n)| *g == key.owner().generation && n.is_some())
    }
    pub fn touch(&mut self, key: NodeKey) {
        let mut next = Some(key);
        let turn = self.turn;
        while let Some(k) = next {
            let n = self.node_mut(k);
            if n.epoch == turn {
                break;
            }
            n.epoch = turn;
            next = n.parent;
        }
    }
    pub(crate) fn adjust(&mut self, mut next: Option<NodeKey>, old: SubtreeDeps, new: SubtreeDeps) {
        if old == new {
            return;
        }
        while let Some(k) = next {
            let n = self.node_mut(k);
            n.deps.replace(old, new);
            next = n.parent;
        }
    }
    pub fn insert(&mut self, parent: Option<NodeKey>, mut style: BoxStyle) -> NodeKey {
        if let Some(p) = parent {
            self.node(p);
        }
        style.overflow = Overflow::computed_pair(style.overflow);
        let deps = style.dependencies(&self.calc);
        let n = TreeNode {
            parent,
            children: vec![],
            anonymous: anonymous_style(&style),
            style,
            text_style: TextStyle::default(),
            text: String::new(),
            epoch: self.turn,
            deps,
        };
        let index = self.free.pop().unwrap_or_else(|| {
            let i = self.slots.len().try_into().expect("node table exhausted");
            self.slots.push((0, None));
            i
        });
        let slot = &mut self.slots[index as usize];
        slot.1 = Some(n);
        let key = NodeKey {
            index,
            generation: slot.0,
        };
        if let Some(p) = parent {
            self.node_mut(p).children.push(key);
            self.adjust(Some(p), SubtreeDeps::default(), deps);
            self.touch(p);
        }
        key
    }
    pub fn set_style(&mut self, k: NodeKey, mut style: BoxStyle) {
        style.overflow = Overflow::computed_pair(style.overflow);
        let old = self.style(k).dependencies(&self.calc);
        let new = style.dependencies(&self.calc);
        self.node_mut(k).anonymous = anonymous_style(&style);
        self.node_mut(k).style = style;
        self.adjust(Some(k), old, new);
        self.touch(k);
    }
    pub fn set_text(&mut self, k: NodeKey, text: String) {
        self.node_mut(k).text = text;
        self.touch(k)
    }
    pub fn set_text_style(&mut self, k: NodeKey, mut style: TextStyle) {
        style.font.font = style.font.font.at_size(style.font.size);
        let with_length = |s: &TextStyle| SubtreeDeps {
            nan_lengths: u64::from(
                matches!(s.vertical_align, VerticalAlign::Length(l) if l.has_nan(&self.calc)),
            ),
            ..SubtreeDeps::default()
        };
        let old = with_length(self.text_style(k));
        let new = with_length(&style);
        // A measurement taken against the old text style describes nothing now:
        // the leaf awaits a post for the new one.
        let restyled = *self.text_style(k) != style;
        if let Some(table) = self.leaves.as_mut().filter(|_| restyled) {
            if matches!(table.get(k), Some(Some(_))) {
                table.set(k, Some(None));
            }
        }
        self.node_mut(k).text_style = style;
        self.adjust(Some(k), old, new);
        self.touch(k)
    }
    fn detach(&mut self, k: NodeKey) {
        if let Some(p) = self.parent(k) {
            self.node_mut(p).children.retain(|&child| child != k);
            self.adjust(Some(p), *self.deps(k), SubtreeDeps::default());
            self.touch(p);
            self.node_mut(k).parent = None;
        }
    }
    /// Index in the destination after removing the child from its old parent.
    pub fn reparent(&mut self, k: NodeKey, p: NodeKey, index: usize) {
        let mut ancestor = Some(p);
        while let Some(a) = ancestor {
            assert_ne!(a, k, "cycle in layout tree");
            ancestor = self.parent(a)
        }
        assert!(index <= self.children(p).len() - usize::from(self.parent(k) == Some(p)));
        self.detach(k);
        self.node_mut(k).parent = Some(p);
        self.node_mut(p).children.insert(index, k);
        self.adjust(Some(p), SubtreeDeps::default(), *self.deps(k));
        self.touch(p);
    }
    pub fn remove(&mut self, k: NodeKey) {
        self.detach(k);
        let mut pending = vec![k];
        while let Some(key) = pending.pop() {
            if let Some(table) = &mut self.leaves {
                table.set(key, None);
            }
            let slot = &mut self.slots[key.index as usize];
            pending.extend(slot.1.take().unwrap().children);
            slot.0 += 1;
            assert!(
                slot.0 < NodeKey::ANONYMOUS_TEXT,
                "node generation exhausted"
            );
            self.free.push(key.index);
            if let Some(removed) = &mut self.removed {
                removed.push(key)
            }
        }
    }
}
impl LayoutTree for SimpleTree {
    /// Table membership, not source availability: a leaf awaiting a post
    /// for its current font is still a leaf, and its frame refuses.
    fn has_measured_leaf(&self, node: NodeKey) -> bool {
        !node.is_anonymous_text()
            && self
                .leaves
                .as_ref()
                .is_some_and(|table| table.get(node).is_some())
    }
    fn children(&self, k: NodeKey) -> &[NodeKey] {
        if k.is_anonymous_text() {
            return &[];
        }
        &self.node(k).children
    }
    fn parent(&self, k: NodeKey) -> Option<NodeKey> {
        if k.is_anonymous_text() {
            return Some(k.owner());
        }
        self.node(k).parent
    }
    fn style(&self, k: NodeKey) -> &BoxStyle {
        let n = self.node(k);
        if k.is_anonymous_text() {
            &n.anonymous
        } else {
            &n.style
        }
    }
    fn text_style(&self, k: NodeKey) -> &TextStyle {
        &self.node(k).text_style
    }
    fn text(&self, k: NodeKey) -> &str {
        &self.node(k).text
    }
    fn epoch(&self, k: NodeKey) -> Epoch {
        self.node(k).epoch
    }
    fn deps(&self, k: NodeKey) -> &SubtreeDeps {
        if k.is_anonymous_text() {
            return &self.anonymous_deps;
        }
        &self.node(k).deps
    }
    fn calc_table(&self) -> &CalcTable {
        &self.calc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_lengths_resolve_with_one_rounding_rule() {
        let mut calc = CalcTable::default();
        let pure = calc.insert(CalcExpression {
            px: -0.02,
            ..Default::default()
        });
        let mixed = calc.insert(CalcExpression {
            px: 0.02,
            fraction: 0.5,
            ..Default::default()
        });
        let percent = |s: &str| s.parse::<AuthoredPercentage>().unwrap();
        let decimal = calc.insert(CalcExpression {
            percent: percent("29"),
            ..Default::default()
        });
        let decimal_sum = calc.insert(CalcExpression {
            px: 0.,
            percent: percent("19").checked_add(percent("10.0")).unwrap(),
            ..Default::default()
        });
        let decimal_difference = calc.insert(CalcExpression {
            px: -1.,
            percent: percent("30").checked_add(percent("1").negated()).unwrap(),
            ..Default::default()
        });
        let hundred = Some(LayoutUnit::from_raw(6400));
        let basis = Some(LayoutUnit::from_raw(3));
        let large_basis = Some(LayoutUnit::from_raw(30720));
        let authored = |s: &str| LengthValue::AuthoredPercent(s.parse().unwrap());
        for (value, basis, raw) in [
            (LengthValue::Auto, basis, None),
            (LengthValue::Px(0.02), None, Some(1)),
            (LengthValue::Px(-0.02), basis, Some(-1)),
            (LengthValue::Percent(0.5), None, None),
            (LengthValue::Percent(0.5), basis, Some(1)),
            (LengthValue::Percent(-0.5), basis, Some(-1)),
            (authored("45"), large_basis, Some(13824)),
            (authored("-2.5e1"), basis, Some(0)),
            (authored("-25.00"), large_basis, Some(-7680)),
            (authored("45"), None, None),
            (authored("8e80"), large_basis, Some(i32::MAX)),
            (authored("8e-80"), large_basis, Some(0)),
            (LengthValue::Calc(pure), None, Some(-1)),
            (LengthValue::Calc(mixed), None, None),
            (LengthValue::Calc(mixed), basis, Some(2)),
            (authored("29"), hundred, Some(1856)),
            (LengthValue::Calc(decimal), hundred, Some(1856)),
            (LengthValue::Calc(decimal_sum), hundred, Some(1856)),
            (LengthValue::Calc(decimal_difference), hundred, Some(1792)),
            (authored("-29"), hundred, Some(-1856)),
            (LengthValue::Calc(decimal), Some(LayoutUnit::ZERO), Some(0)),
            (LengthValue::Calc(decimal), None, None),
        ] {
            assert_eq!(
                resolve_length(value, basis, &calc)
                    .unwrap()
                    .map(LayoutUnit::raw),
                raw
            );
        }
        for value in [
            LengthValue::Px(f32::NAN),
            LengthValue::Percent(f32::NAN),
            LengthValue::Calc(calc.insert(CalcExpression {
                fraction: f64::NAN,
                ..Default::default()
            })),
        ] {
            assert_eq!(
                resolve_length(value, None, &calc),
                Err(UnitDiagnostic::NanInput)
            );
        }
        assert_eq!(
            resolve_length(LengthValue::Px(f32::MAX), None, &calc),
            Ok(Some(LayoutUnit::MAX))
        );
    }
}
