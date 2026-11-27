use exact_layout_unit::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey {
    pub index: u32,
    pub generation: u32,
}
macro_rules! id_types {
    ($($name:ident: $raw:ty),+ $(,)?) => {
        $(
            #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub struct $name(pub $raw);
        )+
    };
}
pub(crate) use id_types;

id_types! {
    SpaceId: u32, FragmentId: u32, LinesId: u32,
    ExclusionSpaceId: u32, BreakTokenId: u32, BreakRules: u32,
    Epoch: u64, EnvRevision: u64, EstimateRevision: u64, Definite: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WritingMode {
    #[default]
    HorizontalTb,
    VerticalRl,
    VerticalLr,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Writing {
    pub mode: WritingMode,
    pub direction: Direction,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MarginStrut {
    pub positive: LayoutUnit,
    pub negative: LayoutUnit,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Fragmentainer {
    pub available_block: LayoutUnit,
    pub break_rules: BreakRules,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HeightProof {
    Definite,
    Measured,
    #[default]
    Unproved,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Baselines {
    pub first: Option<LayoutUnit>,
    pub last: Option<LayoutUnit>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct OutOfFlow {
    pub node: NodeKey,
    /// Physical coordinates of the margin-box start corner, relative to
    /// the exporting fragment's border box and before applying start margins.
    pub static_position: LayoutPoint,
    /// The producing formatting context determines which sides are starts.
    pub static_writing: Writing,
    pub containing_block: Option<PositioningContainer>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PositioningContainer {
    /// Padding rectangle in the same coordinates as the static corner.
    pub padding_box: LayoutRect,
    pub writing: Writing,
}
impl Writing {
    /// Whether each physical start side is the right or bottom side.
    pub fn reversed_physical_axes(self) -> [bool; 2] {
        let rtl = self.direction == Direction::Rtl;
        match self.mode {
            WritingMode::HorizontalTb => [rtl, false],
            WritingMode::VerticalRl => [true, rtl],
            WritingMode::VerticalLr => [false, rtl],
        }
    }
}
impl OutOfFlow {
    pub fn static_offset(
        self,
        axis: usize,
        extent: LayoutUnit,
        margins: LayoutSides,
    ) -> LayoutUnit {
        let (at, low, high) = if axis == 0 {
            (self.static_position.x, margins.left, margins.right)
        } else {
            (self.static_position.y, margins.top, margins.bottom)
        };
        if self.static_writing.reversed_physical_axes()[axis] {
            at - high - extent
        } else {
            at + low
        }
    }

    pub fn forwarded(
        mut self,
        offset: LayoutPoint,
        fragment: &crate::Fragment,
        tree: &dyn crate::LayoutTree,
    ) -> Self {
        self.static_position.x = self.static_position.x + offset.x;
        self.static_position.y = self.static_position.y + offset.y;
        if let Some(cb) = &mut self.containing_block {
            cb.padding_box.x = cb.padding_box.x + offset.x;
            cb.padding_box.y = cb.padding_box.y + offset.y;
        } else {
            let style = tree.style(fragment.node);
            if style.position != crate::Position::Static
                && tree.style(self.node).position != crate::Position::Fixed
            {
                let border = fragment.border;
                self.containing_block = Some(PositioningContainer {
                    padding_box: LayoutRect {
                        x: offset.x + border.left,
                        y: offset.y + border.top,
                        width: fragment.size.width - border.left - border.right,
                        height: fragment.size.height - border.top - border.bottom,
                    },
                    writing: style.writing,
                });
            }
        }
        self
    }
}

/// Counts rather than sticky flags: replacing one contribution preserves its siblings'.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubtreeDeps {
    pub percentage: [u64; 2],
    pub calc: [u64; 2],
    pub available_block: u64,
    pub viewport: u64,
    pub clearance: u64,
    pub nan_lengths: u64,
}
impl SubtreeDeps {
    pub(crate) fn replace(&mut self, old: Self, new: Self) {
        for axis in 0..2 {
            self.percentage[axis] =
                self.percentage[axis] - old.percentage[axis] + new.percentage[axis];
            self.calc[axis] = self.calc[axis] - old.calc[axis] + new.calc[axis];
        }
        self.available_block = self.available_block - old.available_block + new.available_block;
        self.viewport = self.viewport - old.viewport + new.viewport;
        self.clearance = self.clearance - old.clearance + new.clearance;
        self.nan_lengths = self.nan_lengths - old.nan_lengths + new.nan_lengths;
    }
}
