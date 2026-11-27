//! Computed values and the tree read between mutation turns.
use crate::{
    shaper::{FeatureSetId, FontId, Lang},
    types::*,
    AspectRatio,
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
    Calc(CalcId),
}
impl LengthValue {
    fn has_nan(self, calc: &CalcTable) -> bool {
        match self {
            Self::Auto => false,
            Self::Px(n) | Self::Percent(n) => n.is_nan(),
            Self::Calc(id) => calc.get(id).has_nan(),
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
        LengthValue::Percent(p) => {
            if p.is_nan() {
                return Err(UnitDiagnostic::NanInput);
            }
            let Some(basis) = basis else { return Ok(None) };
            percent_px(basis, p)
        }
        LengthValue::Calc(id) => {
            let expr = calc.get(id);
            if expr.has_nan() {
                return Err(UnitDiagnostic::NanInput);
            }
            let basis = if expr.fraction == 0. {
                LayoutUnit::ZERO
            } else {
                let Some(basis) = basis else { return Ok(None) };
                basis
            };
            expr.at(basis)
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcExpression {
    pub px: f64,
    pub fraction: f64,
}
impl CalcExpression {
    fn at(self, basis: LayoutUnit) -> f64 {
        self.px + self.fraction * basis.to_f64()
    }
    fn has_nan(self) -> bool {
        self.px.is_nan() || self.fraction.is_nan()
    }
}
#[derive(Default, Debug)]
pub struct CalcTable {
    expressions: Vec<CalcExpression>,
}
impl CalcTable {
    pub fn insert(&mut self, expression: CalcExpression) -> CalcId {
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
        eval_calc_f64(expr.at(basis), round)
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
    /// Preserves the intrinsic dimensions of replaced items.
    pub replaced: bool,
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
    pub order: i32,
    pub aspect_ratio: Option<AspectRatio>,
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
            order: 0,
            aspect_ratio: None,
            grid: GridStyle::default(),
            grid_container: GridContainerStyle::default(),
            grid_item: GridItemStyle::default(),
            resolved_deps: SubtreeDeps::default(),
        }
    }
}
impl BoxStyle {
    pub fn dependencies(&self, calc: &CalcTable) -> SubtreeDeps {
        let mut deps = self.resolved_deps;
        let mut read = |axis: usize, length: LengthValue| {
            deps.nan_lengths += u64::from(length.has_nan(calc));
            match length {
                LengthValue::Percent(_) => deps.percentage[axis] += 1,
                LengthValue::Calc(id) if calc.get(id).fraction != 0. => deps.calc[axis] += 1,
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
}
pub trait LayoutTree {
    fn children(&self, node: NodeKey) -> &[NodeKey];
    fn parent(&self, node: NodeKey) -> Option<NodeKey>;
    fn style(&self, node: NodeKey) -> &BoxStyle;
    fn text_style(&self, node: NodeKey) -> &TextStyle;
    fn text(&self, node: NodeKey) -> &str;
    fn epoch(&self, node: NodeKey) -> Epoch;
    fn deps(&self, node: NodeKey) -> &SubtreeDeps;
    fn calc_table(&self) -> &CalcTable;
}
struct TreeNode {
    parent: Option<NodeKey>,
    children: Vec<NodeKey>,
    style: BoxStyle,
    text_style: TextStyle,
    text: String,
    epoch: Epoch,
    deps: SubtreeDeps,
}
#[derive(Default)]
pub struct SimpleTree {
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
        assert_eq!(*generation, key.generation);
        n.as_ref().expect("removed node")
    }
    fn node_mut(&mut self, key: NodeKey) -> &mut TreeNode {
        let (generation, n) = &mut self.slots[key.index as usize];
        assert_eq!(*generation, key.generation);
        n.as_mut().expect("removed node")
    }
    pub fn contains(&self, key: NodeKey) -> bool {
        self.slots
            .get(key.index as usize)
            .is_some_and(|(g, n)| *g == key.generation && n.is_some())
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
    pub fn insert(&mut self, parent: Option<NodeKey>, style: BoxStyle) -> NodeKey {
        if let Some(p) = parent {
            self.node(p);
        }
        let deps = style.dependencies(&self.calc);
        let n = TreeNode {
            parent,
            children: vec![],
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
    pub fn set_style(&mut self, k: NodeKey, style: BoxStyle) {
        let old = self.style(k).dependencies(&self.calc);
        let new = style.dependencies(&self.calc);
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
            slot.0 = slot.0.checked_add(1).expect("node generation exhausted");
            self.free.push(key.index);
            if let Some(removed) = &mut self.removed {
                removed.push(key)
            }
        }
    }
}
impl LayoutTree for SimpleTree {
    fn children(&self, k: NodeKey) -> &[NodeKey] {
        &self.node(k).children
    }
    fn parent(&self, k: NodeKey) -> Option<NodeKey> {
        self.node(k).parent
    }
    fn style(&self, k: NodeKey) -> &BoxStyle {
        &self.node(k).style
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
            fraction: 0.,
        });
        let mixed = calc.insert(CalcExpression {
            px: 0.02,
            fraction: 0.5,
        });
        let basis = Some(LayoutUnit::from_raw(3));
        for (value, basis, raw) in [
            (LengthValue::Auto, basis, None),
            (LengthValue::Px(0.02), None, Some(1)),
            (LengthValue::Px(-0.02), basis, Some(-1)),
            (LengthValue::Percent(0.5), None, None),
            (LengthValue::Percent(0.5), basis, Some(1)),
            (LengthValue::Percent(-0.5), basis, Some(-1)),
            (LengthValue::Calc(pure), None, Some(-1)),
            (LengthValue::Calc(mixed), None, None),
            (LengthValue::Calc(mixed), basis, Some(2)),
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
                px: 0.,
                fraction: f64::NAN,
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
