//! The minimal delegated layout seam between `exact-core` and LLP 1186 solvers.
//! `exact-core` owns no layout solver; a session delegates tree layout, subtree
//! relayout boundaries and transactional rollback to a per-session `LayoutDriver`.
use super::{Constraints, LayoutKind, Rect, TextSource};
use crate::{style_ir::ComputedStyle, CoreFault, SlotId};
use alloc::boxed::Box;

/// Why a solver refused a layout the driver handed it. A refusal keeps its name
/// across the seam; admission refuses by the same key where the plan states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LayoutRefusalKey {
    GridTrackLimit,
    WritingMode,
    PositionedBlockAlignment,
    UnlinkedFlex,
    UnlinkedGrid,
    UnlinkedInline,
    UnlinkedColumns,
    UnlinkedSolver,
    Space,
    Fragmentation,
    Length,
    Leaf,
    Node,
    NamedFontBody,
}
impl LayoutRefusalKey {
    pub fn key(self) -> &'static str {
        match self {
            Self::GridTrackLimit => "layout.grid-track-limit",
            Self::WritingMode => "layout.writing-mode",
            Self::PositionedBlockAlignment => "layout.positioned-block-alignment",
            Self::UnlinkedFlex => "layout.solver.flex",
            Self::UnlinkedGrid => "layout.solver.grid",
            Self::UnlinkedInline => "layout.solver.inline",
            Self::UnlinkedColumns => "layout.solver.columns",
            Self::UnlinkedSolver => "layout.solver",
            Self::Space => "layout.space",
            Self::Fragmentation => "layout.fragmentation",
            Self::Length => "layout.length",
            Self::Leaf => "layout.measured-leaf",
            Self::Node => "layout.node",
            Self::NamedFontBody => "layout.named-font-body",
        }
    }
    /// What the author does about the refusal.
    pub fn fix(self) -> &'static str {
        match self {
            Self::GridTrackLimit => "limit the grid to 4,096 tracks per axis",
            Self::NamedFontBody => {
                "give the text an explicit font size, or lay it out at the supported 16-point body"
            }
            _ => "repair the plan or launch URL, or regenerate its evaluator links",
        }
    }
    /// The refusal a key names.
    pub fn named(key: &str) -> Option<Self> {
        const ALL: [LayoutRefusalKey; 14] = [
            LayoutRefusalKey::GridTrackLimit,
            LayoutRefusalKey::WritingMode,
            LayoutRefusalKey::PositionedBlockAlignment,
            LayoutRefusalKey::UnlinkedFlex,
            LayoutRefusalKey::UnlinkedGrid,
            LayoutRefusalKey::UnlinkedInline,
            LayoutRefusalKey::UnlinkedColumns,
            LayoutRefusalKey::UnlinkedSolver,
            LayoutRefusalKey::Space,
            LayoutRefusalKey::Fragmentation,
            LayoutRefusalKey::Length,
            LayoutRefusalKey::Leaf,
            LayoutRefusalKey::Node,
            LayoutRefusalKey::NamedFontBody,
        ];
        ALL.into_iter().find(|k| k.key() == key)
    }
}

/// Scrollport and scrollable extent in 1/64 px units from the solver's `ScrollGeometry`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub overflow_bottom: i32,
}

/// One node's settled geometry emitted by `LayoutDriver::flush` when it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutDelta {
    pub id: SlotId,
    pub rect: Rect,
    pub baseline: i32,
    /// A measured leaf's first baseline from its content top, as the host measured
    /// it; zero for any other box. The box's `baseline` is held inside its height.
    pub first_line: i32,
    pub participates: bool,
    pub scroll: Option<ScrollBounds>,
}

/// Counted solver work from one `LayoutDriver::flush` call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriverStats {
    pub solver_work: u64,
    pub nodes_revalidated: u64,
    pub full_roots: u64,
    pub short_circuits: u64,
    pub child_questions: u64,
    #[cfg(debug_assertions)]
    pub measured_leaf_questions: u64,
    pub host_measurements: u64,
}

/// Per-session persistent layout driver. All mutations and flushes between `begin`
/// and `commit`/`rollback` are transactional (LLP 1190 C5).
pub trait LayoutDriver: core::any::Any {
    fn begin(&mut self);
    fn commit(&mut self);
    /// Undo every mutation and flush since `begin`, in work proportional to what the
    /// turn touched, and return the number of records replayed.
    fn rollback(&mut self) -> u64;

    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        root_space: Option<Constraints>,
    ) -> Result<(), CoreFault>;

    fn unmount(&mut self, id: SlotId) -> Result<(), CoreFault>;

    /// Move `id` among `parent`'s children to sit immediately before `before` (or at the end).
    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault>;

    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault>;
    fn set_text(&mut self, id: SlotId, text: &str) -> Result<(), CoreFault>;
    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault>;
    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault>;

    /// Revalidate dirty subtrees and invoke `emit` only for nodes whose settled
    /// geometry changed since the previous flush or commit.
    fn flush(
        &mut self,
        text: &TextSource,
        emit: &mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> Result<DriverStats, CoreFault>;
}

/// Link-selectable constructor for a session's layout driver.
pub type LayoutDriverFactory = fn() -> Box<dyn LayoutDriver>;
