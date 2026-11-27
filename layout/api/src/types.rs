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
    pub static_position: LayoutPoint,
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
