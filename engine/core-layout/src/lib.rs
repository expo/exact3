//! Persistent LLP 1186 layout driver for `exact-core`.
//!
//! Each `CoreSession` owns one `CoreLayoutDriver` backed by a persistent
//! `exact_layout::LayoutJob`. Style, text and structural edits apply locally
//! inside the driver's transaction; `flush` revalidates only up to the lowest
//! unchanged relayout boundary and emits `LayoutDelta`s only for changed boxes.
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use core::cell::{Cell, RefCell};
use exact_core::{
    layout_seam::{
        font_size, Constraints, DriverStats, LayoutDelta, LayoutDriver, LayoutFlush, LayoutKind,
        LayoutRefusalKey, OwnedTextRun, Rect, ScrollBounds, TextSource,
    },
    style_ir::ComputedStyle,
    CoreFault, SlotId,
};
use exact_layout::no_std_collections::HashMap;
use exact_layout::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;

mod convert;
mod leaf;
pub mod math;
mod modal;
mod state;
mod table;
pub mod templates;
mod text_edit;
mod undo;
mod unmount;
pub use leaf::with_typography;
#[cfg(test)]
use leaf::CoreLeaf;
pub use math::{with_math, MathResolver};
use modal::viewport_style;
pub use terminal::driver_terminal;
use text_edit::{DriverText, TextEdit};
use undo::UndoLog;

fn slot_key(slot: SlotId) -> NodeKey {
    NodeKey {
        index: slot.slot,
        generation: slot.generation,
    }
}

type ButtonMap = Rc<RefCell<HashMap<NodeKey, (bool, Solver)>>>;

/// Block-only driver without inline text shaping (links `exact-layout` + `exact-layout-block`
/// block flow only; zero `exact-text`, zero `flex`, zero `grid`, zero `ButtonFrame`).
pub fn driver_block_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block-only driver with the solvers' inline phase (links `exact-text` and
/// `exact-text-tables`). No plan selects it: it is the reading of what that phase weighs.
pub fn driver_block_with_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + flex driver without inline text shaping and without `ButtonFrame`.
pub fn driver_flex_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    reg.flex = exact_layout_flex::measured_flex_factory;
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + `ButtonFrame` driver without inline text shaping or flex/grid.
pub fn driver_block_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_with_measured_leaves,
        None,
        false,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// Block + flex + `ButtonFrame` driver without inline text shaping.
pub fn driver_flex_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_with_measured_leaves,
        Some(exact_layout_flex::measured_flex_factory),
        false,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// Block + grid driver without inline text shaping, flex or `ButtonFrame`.
pub fn driver_grid_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    table::register_grid_and_table(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + grid + flex driver without inline text shaping or `ButtonFrame`.
pub fn driver_grid_flex_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    reg.flex = exact_layout_flex::measured_flex_factory;
    table::register_grid_and_table(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + grid + `ButtonFrame` driver without inline text shaping or flex.
pub fn driver_grid_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_with_measured_leaves,
        None,
        true,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// Full solver set (block + flex + grid + `ButtonFrame`) without inline text shaping.
pub fn driver_all_without_inline() -> Box<dyn LayoutDriver> {
    Box::new(inspectable_driver())
}

/// The full solver set's driver as its own type, for a check that reads its tables.
pub fn inspectable_driver() -> CoreLayoutDriver {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_with_measured_leaves,
        Some(exact_layout_flex::measured_flex_factory),
        true,
        buttons.clone(),
    );
    CoreLayoutDriver::new(reg, Some(buttons))
}

fn with_buttons(
    block: SolverFactory,
    flex: Option<SolverFactory>,
    grid: bool,
    buttons: ButtonMap,
) -> SolverRegistry {
    let mut reg = SolverRegistry::new(block);
    if let Some(flex) = flex {
        reg.flex = flex;
    }
    if grid {
        table::register_grid_and_table(&mut reg);
    }
    let flex_factory = reg.flex;
    let grid_factory = reg.grid;
    let buttons_active = buttons.clone();
    reg = reg.with_guarded_configured_factory(
        move || !buttons_active.borrow().is_empty(),
        move |q| {
            let &(fits, inner) = buttons.borrow().get(&q.node)?;
            let node = q.node;
            let factory: SolverFactory = match inner {
                Solver::Flex => flex_factory,
                Solver::Grid => grid_factory,
                _ => block,
            };
            Some(Ok(Box::new(exact_layout_block::ButtonFrame::new(
                &q.kind,
                fits,
                move |k| factory(node, k),
            ))))
        },
    );
    reg.register_measured_leaves();
    reg
}

#[derive(Clone)]
struct NodeMeta {
    key: Option<NodeKey>,
    parent: Option<SlotId>,
    kind: LayoutKind,
    /// Shared with every box styled alike (`CoreLayoutDriver::styled`).
    style: Rc<ComputedStyle>,
    text: DriverText,
    /// Held only by a root or a box told its space: most boxes are neither.
    root: Option<Box<RootMeta>>,
    is_caption: bool,
    placed_parent: Option<NodeKey>,
    placed_offset: LayoutPoint,
    size: LayoutSize,
    baseline: LayoutUnit,
    scroll: Option<Box<ScrollBounds>>,
    participates: bool,
    /// The cell its measured leaf writes its first line's baseline to at each
    /// measurement, kept or not.
    first_line: Option<Rc<Cell<i32>>>,
    /// That baseline as of the last layout of this box a flush read: a measurement of
    /// a turn that is rolled back moves the cell and not this.
    first_baseline: i32,
    last_delta: Option<LayoutDelta>,
}

#[derive(Clone, Copy)]
struct RootMeta {
    space: Option<Constraints>,
    /// A root's viewport: the box the solvers place it in, which no slot names.
    viewport: Option<NodeKey>,
}

impl NodeMeta {
    fn root(space: Option<Constraints>, viewport: Option<NodeKey>) -> Option<Box<RootMeta>> {
        (space.is_some() || viewport.is_some()).then(|| Box::new(RootMeta { space, viewport }))
    }
    fn root_space(&self) -> Option<Constraints> {
        self.root.as_ref().and_then(|root| root.space)
    }
    fn viewport(&self) -> Option<NodeKey> {
        self.root.as_ref().and_then(|root| root.viewport)
    }
    fn root_mut(&mut self) -> &mut RootMeta {
        self.root.get_or_insert_with(|| {
            Box::new(RootMeta {
                space: None,
                viewport: None,
            })
        })
    }
}

/// A box made for a slot: its key, a root's viewport, its shared style and the cell
/// its measured leaf writes its first line to.
type NewBox = (
    NodeKey,
    Option<NodeKey>,
    Rc<ComputedStyle>,
    Option<Rc<Cell<i32>>>,
);

enum DriverUndo {
    Insert {
        slot: SlotId,
        key: Option<NodeKey>,
        was_root: bool,
        was_abs: bool,
    },
    Meta {
        slot: SlotId,
        old: Box<NodeMeta>,
    },
    Remove {
        slot: SlotId,
        old: Box<NodeMeta>,
        /// Its place among the roots, which the undo puts it back at.
        root_at: Option<usize>,
        was_abs: bool,
        old_button: Option<(bool, Solver)>,
    },
    RootAdded(SlotId),
    AbsAdded(SlotId),
    AbsRemoved(SlotId),
    ButtonChanged {
        key: NodeKey,
        old: Option<(bool, Solver)>,
    },
    /// A caption made a box of its own was given this key.
    Keyed(NodeKey),
}

struct DriverJob(Option<LayoutSession>);
impl core::ops::Deref for DriverJob {
    type Target = LayoutSession;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("open layout session")
    }
}
impl core::ops::DerefMut for DriverJob {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("open layout session")
    }
}
pub struct CoreLayoutDriver {
    job: DriverJob,
    key_to_slot: Pages<SlotId>,
    /// A record is held apart from the table, whose spare room is then a pointer wide.
    nodes: Pages<Box<NodeMeta>>,
    roots: Vec<SlotId>,
    /// The boxes whose containing block is not their parent: the frame of each is
    /// re-read when a box moves, because a box between the two may have.
    abs_nodes: BTreeSet<SlotId>,
    buttons: Option<ButtonMap>,
    measurer: Rc<RefCell<TextSource>>,
    asked: Rc<Cell<u64>>,
    txn_active: bool,
    rollback_count: Option<usize>,
    /// Leaves replaced since the last flush, published again whatever the receipts
    /// name: a first line can move while its box does not.
    releafed: Vec<SlotId>,
    undo: UndoLog,
    text_edit: Option<TextEdit>,
    meta_saved: NodeMarks,
    /// The styles of the boxes most recently styled, most recent last.
    styled: Vec<(LayoutKind, Rc<ComputedStyle>, Rc<BoxStyle>)>,
    /// Those styles as the turn found them, once it first changed them: a style the
    /// turn converted may name a calculation its rollback takes back.
    styled_before: Option<Vec<(LayoutKind, Rc<ComputedStyle>, Rc<BoxStyle>)>>,
    /// Each caption by the box that holds it, in order: a native button's, and a
    /// caption's own. None of them is a box of the solvers until it leaves the button.
    captions: Vec<(SlotId, SlotId)>,
    /// Those captions as the turn found them, once it first changed them.
    captions_before: Option<Vec<(SlotId, SlotId)>>,
    /// Host-reported natural sizes of replaced image boxes, in points.
    intrinsic: BTreeMap<SlotId, (f32, f32)>,
    /// Those natural sizes as the turn found them, once it first changed them.
    intrinsic_before: Option<BTreeMap<SlotId, (f32, f32)>>,
    /// Measurement reservation strings for live `<time>` text leaves.
    reservations: BTreeMap<SlotId, Rc<str>>,
    reservations_before: Option<BTreeMap<SlotId, Rc<str>>>,
    /// Optional multi-run styled spans attached to Tier-1 text leaves (LLP 1186.005 D1).
    text_runs: BTreeMap<SlotId, Rc<[OwnedTextRun]>>,
    text_runs_before: Option<BTreeMap<SlotId, Rc<[OwnedTextRun]>>>,
    /// The document root viewport, mirrored into out-of-flow modal dialog blocks.
    viewport_space: Constraints,
    viewport_space_before: Option<Constraints>,
    safe_area: [i32; 4],
    safe_area_before: Option<[i32; 4]>,
    covered: BTreeSet<SlotId>,
    covered_before: Option<BTreeSet<SlotId>>,
    math: Option<math::MathResolver>,
    /// HTML table grids, allocated lazily only when a session mounts table parts.
    tables: Option<Box<table::Tables>>,
    tables_before: Option<Option<Box<table::Tables>>>,
    terminal_tables: bool,
    /// An unmount some of whose box's children are still to be made roots.
    unmounting: Option<Box<unmount::Unmounting>>,
    columns: Option<templates::Columns>,
    typography: Option<leaf::Typography>,
}

/// Asserts that the driver has no unmount unfinished (LLP 1186 §3.1).
macro_rules! unmounted {
    ($driver:expr, $call:literal) => {
        debug_assert!(
            $driver.unmounting.is_none(),
            concat!("`", $call, "` before the unmount is finished")
        );
        text_edit_call!($driver, $call)
    };
}

macro_rules! text_edit_call {
    ($driver:expr, $call:literal) => {
        #[cfg(debug_assertions)]
        if let Some(edit) = &$driver.text_edit {
            assert!(
                edit.call == $call,
                "`{}` before the {} is finished",
                $call,
                edit.call
            );
        }
    };
}

impl CoreLayoutDriver {
    /// Return the job and its driver records to a queue the closing host can poll.
    pub fn retire(mut self) -> LayoutReleases {
        self.detach().unwrap()
    }

    fn detach(&mut self) -> Option<LayoutReleases> {
        let job = self.job.0.take()?;
        let arena = job.arena();
        core::mem::take(&mut self.nodes).retire(arena);
        core::mem::take(&mut self.key_to_slot).retire(arena);
        core::mem::take(&mut self.undo).retire(arena);
        arena.retire_values(core::mem::take(&mut self.abs_nodes));
        self.meta_saved.reclaim(arena);
        if let Some(edit) = self.text_edit.take() {
            edit.retire(arena);
        }
        Some(job.retire())
    }

    /// Complete one part of a turn's commit without issuing another turn. The records
    /// that undo the turn are discarded once the job has kept it, 32 a charge.
    pub fn commit_step(&mut self, budget: &mut Budget) -> bool {
        unmounted!(self, "commit");
        debug_assert!(self.txn_active, "`commit` with no turn open");
        if !self.job.commit_txn(budget) {
            return false;
        }
        while !self.undo.is_empty() {
            if !budget.charge(1) {
                return false;
            }
            for _ in 0..32 {
                let Some(item) = self.undo.pop() else { break };
                drop(item);
            }
        }
        self.txn_active = false;
        self.styled_before = None;
        self.captions_before = None;
        self.intrinsic_before = None;
        self.reservations_before = None;
        self.text_runs_before = None;
        self.viewport_space_before = None;
        self.safe_area_before = None;
        self.covered_before = None;
        self.tables_before = None;
        self.meta_saved.reclaim(self.job.arena());
        self.undo.settle();
        self.poll_releases();
        true
    }

    pub fn rollback_step(&mut self, budget: &mut Budget) -> Option<u64> {
        unmounted!(self, "rollback");
        debug_assert!(self.txn_active, "`rollback` with no turn open");
        if self.rollback_count.is_none() {
            self.rollback_count = Some(self.job.rollback_txn(budget)? + self.undo.len());
        }
        while !self.undo.is_empty() {
            if !budget.charge(1) {
                return None;
            }
            for _ in 0..32 {
                let Some(item) = self.undo.pop() else { break };
                self.undo_one(item);
            }
        }
        self.txn_active = false;
        self.meta_saved.reclaim(self.job.arena());
        // A leaf the turn replaced is put back: nothing is to be published again.
        self.releafed.clear();
        if let Some(styled) = self.styled_before.take() {
            self.styled = styled;
        }
        if let Some(captions) = self.captions_before.take() {
            self.captions = captions;
        }
        if let Some(intrinsic) = self.intrinsic_before.take() {
            self.intrinsic = intrinsic;
        }
        if let Some(reservations) = self.reservations_before.take() {
            self.reservations = reservations;
        }
        if let Some(runs) = self.text_runs_before.take() {
            self.text_runs = runs;
        }
        if let Some(space) = self.viewport_space_before.take() {
            self.viewport_space = space;
        }
        if let Some(safe) = self.safe_area_before.take() {
            self.safe_area = safe;
        }
        if let Some(covered) = self.covered_before.take() {
            self.covered = covered;
        }
        if let Some(tables) = self.tables_before.take() {
            self.tables = tables;
        }
        self.undo.settle();
        self.poll_releases();
        self.rollback_count.take().map(|n| n as u64)
    }

    fn undo_one(&mut self, item: DriverUndo) {
        match item {
            DriverUndo::Insert {
                slot,
                key,
                was_root,
                was_abs,
            } => {
                self.nodes.remove(&slot_key(slot));
                if let Some(k) = key {
                    self.key_to_slot.remove(&k);
                }
                if was_root {
                    self.roots.retain(|&r| r != slot);
                }
                if was_abs {
                    self.abs_nodes.remove(&slot);
                }
            }
            DriverUndo::Meta { slot, old } => {
                self.nodes.insert(slot_key(slot), old);
            }
            DriverUndo::Remove {
                slot,
                old,
                root_at,
                was_abs,
                old_button,
            } => {
                if let Some(k) = old.key {
                    self.key_to_slot.insert(k, slot);
                    if let (Some(b), Some(entry)) = (&self.buttons, old_button) {
                        b.borrow_mut().insert(k, entry);
                    }
                }
                self.nodes.insert(slot_key(slot), old);
                if let Some(at) = root_at.filter(|_| !self.roots.contains(&slot)) {
                    self.roots.insert(at.min(self.roots.len()), slot);
                }
                if was_abs {
                    self.abs_nodes.insert(slot);
                }
            }
            DriverUndo::RootAdded(slot) => {
                self.roots.retain(|&r| r != slot);
            }
            DriverUndo::AbsAdded(slot) => {
                self.abs_nodes.remove(&slot);
            }
            DriverUndo::AbsRemoved(slot) => {
                self.abs_nodes.insert(slot);
            }
            DriverUndo::Keyed(key) => {
                self.key_to_slot.remove(&key);
            }
            DriverUndo::ButtonChanged { key, old } => {
                if let Some(b) = &self.buttons {
                    let mut m = b.borrow_mut();
                    match old {
                        Some(v) => {
                            m.insert(key, v);
                        }
                        None => {
                            m.remove(&key);
                        }
                    }
                }
            }
        }
    }

    /// Each checkpoint can reclaim one batch. Any remainder stays with the session.
    fn poll_releases(&mut self) {
        self.job.releases().step(&mut Budget::new(1));
        self.job.drain_releases(32);
    }

    fn new(registry: SolverRegistry, buttons: Option<ButtonMap>) -> Self {
        Self {
            job: DriverJob(Some(LayoutReleases::default().into_job(
                1,
                1,
                SimpleTree::default(),
                registry,
            ))),
            key_to_slot: Pages::default(),
            nodes: Pages::default(),
            roots: Vec::new(),
            abs_nodes: BTreeSet::new(),
            buttons,
            measurer: Rc::new(RefCell::new(TextSource::default())),
            asked: Rc::new(Cell::new(0)),
            txn_active: false,
            rollback_count: None,
            releafed: Vec::new(),
            undo: UndoLog::default(),
            text_edit: None,
            meta_saved: NodeMarks::default(),
            styled: Vec::new(),
            styled_before: None,
            captions: Vec::new(),
            captions_before: None,
            intrinsic: BTreeMap::new(),
            intrinsic_before: None,
            reservations: BTreeMap::new(),
            reservations_before: None,
            text_runs: BTreeMap::new(),
            text_runs_before: None,
            viewport_space: Constraints::default(),
            viewport_space_before: None,
            safe_area: [0; 4],
            safe_area_before: None,
            covered: BTreeSet::new(),
            covered_before: None,
            math: None,
            tables: None,
            tables_before: None,
            terminal_tables: false,
            unmounting: None,
            columns: None,
            typography: None,
        }
    }

    fn captions_mut(&mut self) -> &mut Vec<(SlotId, SlotId)> {
        if self.txn_active && self.captions_before.is_none() {
            self.captions_before = Some(self.captions.clone());
        }
        &mut self.captions
    }

    /// The captions `holder` holds, in order, taken from it.
    fn take_captions(&mut self, holder: SlotId) -> Vec<SlotId> {
        if !self.captions.iter().any(|&(h, _)| h == holder) {
            return Vec::new();
        }
        let held = self.captions.iter().filter(|&&(h, _)| h == holder);
        let taken = held.map(|&(_, c)| c).collect();
        self.captions_mut().retain(|&(h, _)| h != holder);
        taken
    }

    /// A box of the solvers for a slot: under `parent`, or a root in a viewport of its
    /// own, with its measured leaf and its button rule.
    fn new_box(
        &mut self,
        id: SlotId,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &DriverText,
        parent: Option<NodeKey>,
        space: Constraints,
    ) -> Result<NewBox, CoreFault> {
        let modal = kind.is_top_layer() && parent.is_some();
        let block_space = if modal { self.viewport_space } else { space };
        let (shared, box_style) = self.styled_for(id, kind, style)?;
        let viewport = (parent.is_none() || modal)
            .then(|| self.job.txn_insert(None, viewport_style(block_space)));
        let host = if modal { viewport } else { parent.or(viewport) };
        let key = self.job.txn_insert_shared(host, box_style.clone());
        let mut first_line = None;
        if Self::is_measured_leaf(kind) {
            let (leaf, cell) = self.make_leaf(id, kind, style, text);
            self.job.txn_set_leaf(key, Some(leaf));
            first_line = Some(cell);
        }
        if kind == LayoutKind::ButtonBox {
            self.update_button_registration(key, kind, &box_style);
        }
        Ok((key, viewport, shared, first_line))
    }

    /// A caption that leaves its button becomes a box of the solvers: a root in a
    /// viewport of its own, or a child of `parent`. Its own captions follow it unless
    /// it is itself a native button.
    fn uncaption(&mut self, slot: SlotId, parent: Option<NodeKey>) -> Result<(), CoreFault> {
        let Some(meta) = self
            .nodes
            .get(&slot_key(slot))
            .filter(|meta| meta.is_caption)
        else {
            return Ok(());
        };
        let (kind, style, text) = (meta.kind, meta.style.clone(), meta.text.clone());
        let space = meta.root_space().unwrap_or_default();
        self.save_meta(slot);
        let (key, viewport, shared, first_line) =
            self.new_box(slot, kind, &style, &text, parent, space)?;
        self.key_to_slot.insert(key, slot);
        if self.txn_active {
            self.undo.push(DriverUndo::Keyed(key));
        }
        let meta = self.nodes.find_mut(&slot_key(slot)).unwrap();
        (meta.key, meta.is_caption, meta.style) = (Some(key), false, shared);
        meta.first_line = first_line;
        if Self::is_measured_leaf(kind) {
            self.releafed.push(slot);
        }
        if parent.is_none() {
            meta.parent = None;
            meta.root_mut().viewport = viewport;
            if !self.roots.contains(&slot) {
                self.roots.push(slot);
                if self.txn_active {
                    self.undo.push(DriverUndo::RootAdded(slot));
                }
            }
        }
        if !matches!(
            kind,
            LayoutKind::Button | LayoutKind::Svg | LayoutKind::WebView
        ) {
            for caption in self.take_captions(slot) {
                self.uncaption(caption, Some(key))?;
            }
        }
        Ok(())
    }

    /// Keep a box's record as it stood before the turn first changed it. A box the turn
    /// inserted keeps none: undoing the insertion drops it.
    fn save_meta(&mut self, slot: SlotId) {
        if !self.txn_active || !self.meta_saved.insert(slot_key(slot)) {
            return;
        }
        if let Some(old) = self.nodes.find(&slot_key(slot)).cloned() {
            self.undo.push(DriverUndo::Meta { slot, old });
        }
    }

    /// The solvers' key of a slot's box; a caption has none.
    fn key_of(&self, slot: SlotId) -> Option<NodeKey> {
        self.nodes.find(&slot_key(slot)).and_then(|meta| meta.key)
    }

    /// Record where the solver placed a box, and whether that is in its parent.
    fn place(&mut self, slot: SlotId, placed_parent: Option<NodeKey>, offset: LayoutPoint) {
        let Some(meta) = self.nodes.find_mut(&slot_key(slot)) else {
            return;
        };
        meta.placed_parent = placed_parent;
        meta.placed_offset = offset;
        let parent = meta.parent;
        let in_parent = parent.and_then(|p| self.key_of(p));
        self.set_abs(slot, parent.is_some() && placed_parent != in_parent);
    }

    fn set_abs(&mut self, slot: SlotId, is_abs: bool) {
        if is_abs {
            if self.abs_nodes.insert(slot) && self.txn_active {
                self.undo.push(DriverUndo::AbsAdded(slot));
            }
        } else if self.abs_nodes.remove(&slot) && self.txn_active {
            self.undo.push(DriverUndo::AbsRemoved(slot));
        }
    }

    fn set_button_entry(&mut self, key: NodeKey, entry: Option<(bool, Solver)>) {
        let Some(map) = &self.buttons else { return };
        let old = {
            let mut m = map.borrow_mut();
            match entry {
                Some(v) => m.insert(key, v),
                None => m.remove(&key),
            }
        };
        if old != entry && self.txn_active {
            self.undo.push(DriverUndo::ButtonChanged { key, old });
        }
    }

    /// A box's computed style and the solvers' style of it, each shared with the boxes
    /// of its kind styled alike among the last few styled: the rows of a list hold one
    /// of each between them, and a style is converted once.
    fn styled(
        &mut self,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) -> Result<(Rc<ComputedStyle>, Rc<BoxStyle>), CoreFault> {
        if kind.is_top_layer() || (self.math.is_some() && math::has_math(style)) {
            let mut solved = self.box_style(kind, style)?;
            solved.overflow = Overflow::computed_pair(solved.overflow);
            return Ok((Rc::new(style.clone()), Rc::new(solved)));
        }
        const KEPT: usize = 8;
        let same = |(k, computed, _): &(LayoutKind, Rc<ComputedStyle>, _)| {
            *k == kind && **computed == *style
        };
        if self.txn_active && self.styled_before.is_none() {
            self.styled_before = Some(self.styled.clone());
        }
        if let Some(at) = self.styled.iter().rposition(same) {
            if at + 1 != self.styled.len() {
                let found = self.styled.remove(at);
                self.styled.push(found);
            }
        } else {
            let mut solved = self.box_style(kind, style)?;
            solved.overflow = Overflow::computed_pair(solved.overflow);
            if self.styled.len() == KEPT {
                self.styled.remove(0);
            }
            self.styled
                .push((kind, Rc::new(style.clone()), Rc::new(solved)));
        }
        let (_, computed, solved) = self.styled.last().unwrap();
        Ok((computed.clone(), solved.clone()))
    }

    /// A button box's rule, read from the box its solver places it in: its parent, or
    /// a root's viewport, a block.
    fn update_button_registration(&mut self, key: NodeKey, kind: LayoutKind, box_style: &BoxStyle) {
        if self.buttons.is_none() {
            return;
        }
        if kind == LayoutKind::ButtonBox {
            let tree = self.job.tree();
            let parent_disp = tree.parent(key).map(|pk| tree.style(pk).display);
            let fits = exact_layout_block::button_fits(box_style, parent_disp);
            let inner = match box_style.display {
                Display::Flex => Solver::Flex,
                Display::Grid => Solver::Grid,
                _ => Solver::Block,
            };
            self.set_button_entry(key, Some((fits, inner)));
        } else {
            self.set_button_entry(key, None);
        }
    }
}

fn scroll_bounds(scroll: Option<ScrollGeometry>) -> Option<ScrollBounds> {
    scroll.map(|s| ScrollBounds {
        left: s.port.x.raw(),
        top: s.port.y.raw(),
        width: s.port.width.raw(),
        height: s.port.height.raw(),
        overflow_bottom: s.overflow.y.raw().saturating_add(s.overflow.height.raw()),
    })
}

/// A solver's refusal under the name the author reads.
fn refused(refusal: LayoutRefusal) -> CoreFault {
    use LayoutRefusalKey as Key;
    CoreFault::LayoutRefused(match refusal {
        LayoutRefusal::GridTrackLimit { .. } => Key::GridTrackLimit,
        LayoutRefusal::UnsupportedWritingMode => Key::WritingMode,
        // The core hands a block one alignment only: a positioned box's own.
        LayoutRefusal::UnlinkedSolver("block alignment" | "positioned block alignment") => {
            Key::PositionedBlockAlignment
        }
        LayoutRefusal::UnlinkedSolver("flex") => Key::UnlinkedFlex,
        LayoutRefusal::UnlinkedSolver("grid") => Key::UnlinkedGrid,
        LayoutRefusal::UnlinkedSolver("inline" | "shaping") => Key::UnlinkedInline,
        LayoutRefusal::UnlinkedSolver("columns") => Key::UnlinkedColumns,
        LayoutRefusal::UnlinkedSolver(_) => Key::UnlinkedSolver,
        LayoutRefusal::UnsupportedSpace | LayoutRefusal::Busy => Key::Space,
        LayoutRefusal::UnsupportedFragmentation(_) => Key::Fragmentation,
        // A sizing keyword only a flex container reads, on a box none reads it for, is a
        // size the box cannot take. The core's styles carry no such keyword.
        LayoutRefusal::InvalidLength(_) | LayoutRefusal::MisplacedFlexItemKeywords => Key::Length,
        LayoutRefusal::Leaf(_) => Key::Leaf,
        LayoutRefusal::UnknownNode => Key::Node,
    })
}

impl LayoutDriver for CoreLayoutDriver {
    fn retire(self: Box<Self>) -> exact_core::layout_seam::LayoutRetirement {
        let owner = (*self).retire();
        Box::new(move || owner.step(&mut Budget::new(1)))
    }

    fn set_text_source(&mut self, source: &TextSource) {
        unmounted!(self, "set_text_source");
        debug_assert!(!self.txn_active, "install the text source before the turn");
        *self.measurer.borrow_mut() = source.clone();
    }

    fn begin(&mut self) {
        unmounted!(self, "begin");
        // The job's own turn can have ended while the driver still holds its records.
        debug_assert!(!self.txn_active, "`begin` before the turn is finished");
        self.job.begin_txn();
        self.txn_active = true;
        self.releafed.clear();
        debug_assert!(self.undo.is_empty());
        debug_assert!(self.meta_saved.is_empty());
    }

    fn commit(&mut self) -> bool {
        self.commit_step(&mut Budget::new(1))
    }

    fn rollback(&mut self) -> Option<u64> {
        self.rollback_step(&mut Budget::new(1))
    }

    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        root_space: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        unmounted!(self, "mount");
        #[cfg(debug_assertions)]
        if let Some(edit) = &self.text_edit {
            let held = edit.mount.as_ref().unwrap();
            assert!(
                (held.parent, held.kind, &held.style, held.space)
                    == (parent, kind, style, root_space),
                "pending mount arguments changed"
            );
        }
        let is_caption = kind == LayoutKind::Metadata
            || parent
                .and_then(|p| self.nodes.find(&slot_key(p)))
                .is_some_and(|p| {
                    matches!(
                        p.kind,
                        LayoutKind::Button | LayoutKind::Svg | LayoutKind::WebView
                    ) || p.is_caption
                });
        let grid = !is_caption && self.keeps_line_lengths(kind);
        let core::task::Poll::Ready(text) =
            TextEdit::poll(&mut self.text_edit, "mount", id, text, None, grid)?
        else {
            #[cfg(debug_assertions)]
            self.text_edit
                .as_mut()
                .unwrap()
                .mount
                .get_or_insert_with(|| {
                    Box::new(text_edit::MountIdentity {
                        parent,
                        kind,
                        style: style.clone(),
                        space: root_space,
                    })
                });
            return Ok(false);
        };
        let text = text.expect("a mount has no previous text");
        if is_caption {
            let meta = NodeMeta {
                key: None,
                parent,
                kind,
                style: Rc::new(style.clone()),
                text,
                root: NodeMeta::root(root_space, None),
                is_caption: true,
                placed_parent: None,
                placed_offset: LayoutPoint::default(),
                size: LayoutSize::default(),
                baseline: LayoutUnit::ZERO,
                scroll: None,
                participates: false,
                first_line: None,
                first_baseline: 0,
                last_delta: None,
            };
            self.nodes.insert(slot_key(id), Box::new(meta));
            if self.txn_active {
                self.meta_saved.insert(slot_key(id));
                self.undo.push(DriverUndo::Insert {
                    slot: id,
                    key: None,
                    was_root: false,
                    was_abs: false,
                });
            }
            if let Some(p) = parent {
                self.captions_mut().push((p, id));
            }
            return Ok(true);
        }
        let parent_key = parent
            .map(|p| self.key_of(p).ok_or(CoreFault::StaleSlot))
            .transpose()?;
        let space = root_space.unwrap_or_default();
        if parent.is_none() {
            self.set_viewport_space(space);
        }
        let modal = kind.is_top_layer() && parent.is_some();
        let meta_space = if modal {
            Some(self.viewport_space)
        } else {
            root_space
        };
        let (key, viewport, shared, first_line) =
            self.new_box(id, kind, style, &text, parent_key, space)?;
        let was_root = viewport.is_some();
        if was_root {
            self.roots.push(id);
        }
        self.key_to_slot.insert(key, id);
        self.nodes.insert(
            slot_key(id),
            Box::new(NodeMeta {
                key: Some(key),
                parent,
                kind,
                style: shared,
                text,
                root: NodeMeta::root(meta_space, viewport),
                is_caption: false,
                placed_parent: None,
                placed_offset: LayoutPoint::default(),
                size: LayoutSize::default(),
                baseline: LayoutUnit::ZERO,
                scroll: None,
                participates: false,
                first_line,
                first_baseline: 0,
                last_delta: None,
            }),
        );
        if self.txn_active {
            self.meta_saved.insert(slot_key(id));
            self.undo.push(DriverUndo::Insert {
                slot: id,
                key: Some(key),
                was_root,
                was_abs: false,
            });
        }
        self.table_on_mount(id, parent, kind);
        Ok(true)
    }

    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        text_edit_call!(self, "unmount");
        self.unmount_step(id)
    }

    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
        unmounted!(self, "place_before");
        let Some(key) = self.key_of(id) else {
            // A caption keeps its place in its button's list, which orders it when it
            // leaves the button.
            if self.captions.contains(&(parent, id)) {
                let list = self.captions_mut();
                list.retain(|&pair| pair != (parent, id));
                let at = before.and_then(|b| list.iter().position(|&pair| pair == (parent, b)));
                list.insert(at.unwrap_or(list.len()), (parent, id));
            }
            return Ok(());
        };
        if self
            .nodes
            .find(&slot_key(id))
            .is_some_and(|m| m.viewport().is_some())
        {
            return Ok(());
        }
        if self.table_place_before(id, parent, before) {
            return Ok(());
        }
        let Some(parent_key) = self.key_of(parent) else {
            return Err(CoreFault::StaleSlot);
        };
        let children = self.job.tree().children(parent_key);
        let index = |key| {
            self.job
                .tree()
                .child_index(key)
                .filter(|&i| children.get(i) == Some(&key))
                .ok_or(CoreFault::StaleBase)
        };
        let old_idx = index(key)?;
        let post_removal_idx = match before {
            None => children.len() - 1,
            Some(b) => {
                let b_key = self.key_of(b).ok_or(CoreFault::StaleBase)?;
                let b_idx = index(b_key)?;
                if b_idx > old_idx {
                    b_idx - 1
                } else {
                    b_idx
                }
            }
        };
        if post_removal_idx != old_idx {
            self.job.txn_reparent(key, parent_key, post_removal_idx);
        }
        Ok(())
    }

    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        unmounted!(self, "set_style");
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        if meta.is_caption {
            self.save_meta(id);
            self.nodes.find_mut(&slot_key(id)).unwrap().style = Rc::new(style.clone());
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let kind = meta.kind;
        let font_changed = Self::is_measured_leaf(kind)
            && (font_size(kind, &meta.style) != font_size(kind, style)
                || (self.typography.is_some()
                    && meta.style.measurement_typography() != style.measurement_typography()));
        let text_copy = if font_changed {
            Some(meta.text.clone())
        } else {
            None
        };
        self.save_meta(id);
        let (shared, box_style) = self.styled_for(id, kind, style)?;
        self.nodes.find_mut(&slot_key(id)).unwrap().style = shared;
        self.update_button_registration(key, kind, &box_style);
        let display = self.job.tree().style(key).display;
        let redisplayed = display != box_style.display;
        self.job.txn_set_shared_style(key, box_style);
        if redisplayed && self.buttons.is_some() {
            // A button box is sized by a rule its parent's display selects.
            for child in self.job.tree().children(key).to_vec() {
                let slot = self.key_to_slot.find(&child);
                let button = slot.and_then(|slot| self.nodes.find(&slot_key(*slot)));
                if button.is_some_and(|meta| meta.kind == LayoutKind::ButtonBox) {
                    let style = self.job.tree().style(child).clone();
                    self.update_button_registration(child, LayoutKind::ButtonBox, &style);
                    self.job.mark_dirty(child);
                }
            }
        }
        if let Some(text) = text_copy {
            let (leaf, cell) = self.make_leaf(id, kind, style, &text);
            self.job.txn_set_leaf(key, Some(leaf));
            self.nodes.find_mut(&slot_key(id)).unwrap().first_line = Some(cell);
            self.releafed.push(id);
        }
        self.table_on_style(id, kind);
        Ok(())
    }

    fn set_text(&mut self, id: SlotId, text: &str) -> Result<bool, CoreFault> {
        unmounted!(self, "set_text");
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(true);
        };
        let grid = !meta.is_caption && self.keeps_line_lengths(meta.kind);
        let result = TextEdit::poll(
            &mut self.text_edit,
            "set_text",
            id,
            text,
            Some(&meta.text),
            grid,
        )?;
        let changed = match result {
            core::task::Poll::Pending => return Ok(false),
            core::task::Poll::Ready(None) => return Ok(true),
            core::task::Poll::Ready(Some(text)) => text,
        };
        self.clear_text_runs(id);
        let meta = self.nodes.find(&slot_key(id)).unwrap();
        let leaf = if !meta.is_caption && Self::is_measured_leaf(meta.kind) {
            let key = meta.key.ok_or(CoreFault::StaleSlot)?;
            Some((key, self.make_leaf(id, meta.kind, &meta.style, &changed)))
        } else {
            None
        };
        self.save_meta(id);
        let meta = self.nodes.find_mut(&slot_key(id)).unwrap();
        meta.text = changed;
        if let Some((key, (leaf, cell))) = leaf {
            self.job.txn_set_leaf(key, Some(leaf));
            meta.first_line = Some(cell);
            self.releafed.push(id);
        }
        Ok(true)
    }

    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        unmounted!(self, "set_kind");
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        if meta.kind == kind {
            return Ok(());
        }
        if meta.is_caption {
            self.save_meta(id);
            self.nodes.find_mut(&slot_key(id)).unwrap().kind = kind;
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let old_kind = meta.kind;
        let style = meta.style.clone();
        let text = meta.text.clone();
        self.save_meta(id);
        self.nodes.find_mut(&slot_key(id)).unwrap().kind = kind;
        if old_kind.is_top_layer() || kind.is_top_layer() {
            self.reparent_modal(id, key, old_kind, kind)?;
        }
        let (_, box_style) = self.styled(kind, &style)?;
        self.update_button_registration(key, kind, &box_style);
        self.job.txn_set_shared_style(key, box_style);
        let first_line = if Self::is_measured_leaf(kind) {
            let (leaf, cell) = self.make_leaf(id, kind, &style, &text);
            self.job.txn_set_leaf(key, Some(leaf));
            Some(cell)
        } else {
            self.job.txn_set_leaf(key, None);
            None
        };
        self.nodes.find_mut(&slot_key(id)).unwrap().first_line = first_line;
        self.releafed.push(id);
        self.table_on_kind(id, old_kind, kind);
        Ok(())
    }

    fn set_text_runs(
        &mut self,
        id: SlotId,
        runs: Option<alloc::boxed::Box<[OwnedTextRun]>>,
    ) -> Result<(), CoreFault> {
        unmounted!(self, "set_text_runs");
        self.set_slot_text_runs(id, runs)
    }

    fn set_intrinsic_size(
        &mut self,
        id: SlotId,
        size: Option<(f32, f32)>,
    ) -> Result<(), CoreFault> {
        unmounted!(self, "set_intrinsic_size");
        self.set_image_intrinsic(id, size)
    }

    fn set_text_reservation(
        &mut self,
        id: SlotId,
        reservation: Option<&str>,
    ) -> Result<(), CoreFault> {
        unmounted!(self, "set_text_reservation");
        self.set_leaf_reservation(id, reservation)
    }

    fn set_table_span(
        &mut self,
        id: SlotId,
        row: bool,
        span: Option<u32>,
    ) -> Result<(), CoreFault> {
        unmounted!(self, "set_table_span");
        self.table_set_span(id, row, span);
        Ok(())
    }

    fn set_insets(&mut self, values: [i32; 4]) -> Result<(), CoreFault> {
        unmounted!(self, "set_insets");
        self.update_safe_area(values)
    }

    fn set_covered(&mut self, id: SlotId, covered: bool) -> Result<(), CoreFault> {
        unmounted!(self, "set_covered");
        self.apply_covered(id, covered)
    }

    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        unmounted!(self, "constrain_root");
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        if meta.root_space() == Some(space) {
            return Ok(());
        }
        let viewport = meta.viewport();
        let is_doc_root = meta.parent.is_none();
        self.save_meta(id);
        self.nodes.find_mut(&slot_key(id)).unwrap().root_mut().space = Some(space);
        if let Some(viewport) = viewport {
            self.job.txn_set_style(viewport, viewport_style(space));
        }
        if is_doc_root {
            self.resize_modal_blocks(space)?;
            self.restyle_math_nodes()?;
        }
        Ok(())
    }

    fn flush<'a>(
        &'a mut self,
        text: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        Box::pin(async move {
            let slices = LayoutCheckpoints::default();
            let mut work = core::pin::pin!(self.flush_at(text, emit, &slices));
            core::future::poll_fn(|cx| {
                let poll = slices.poll(work.as_mut(), &mut Budget::new(1));
                if poll.is_pending() {
                    cx.waker().wake_by_ref();
                }
                poll
            })
            .await
        })
    }

    fn flush_sync(
        &mut self,
        text: &TextSource,
        emit: &mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> Result<DriverStats, CoreFault> {
        let slices = LayoutCheckpoints::default();
        let mut work = core::pin::pin!(self.flush_at(text, emit, &slices));
        slices.run_to_completion(work.as_mut(), &mut Budget::new(u32::MAX))
    }
}

impl CoreLayoutDriver {
    pub async fn flush_at(
        &mut self,
        text: &TextSource,
        emit: &mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
        slices: &LayoutCheckpoints,
    ) -> Result<DriverStats, CoreFault> {
        unmounted!(self, "flush");
        self.poll_releases();
        self.refresh_tables()?;
        *self.measurer.borrow_mut() = text.clone();
        self.summarize_measured_text(slices).await?;
        self.asked.set(0);
        let mut root_specs = Vec::with_capacity(self.roots.len());
        for &slot in &self.roots {
            slices.charge().await;
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            let Some(viewport) = meta.viewport() else {
                continue;
            };
            let space = meta.root_space().unwrap_or_default();
            let w = LayoutUnit::from_raw(space.width);
            let h = LayoutUnit::from_raw(space.height);
            let cs = ConstraintSpace {
                available: [Available::Definite(w), Available::Definite(h)],
                percent_basis: [Some(w), Some(h)],
                writing: self.job.tree().style(viewport).writing,
                ..Default::default()
            };
            root_specs.push((viewport, cs, Solver::Block));
        }
        let mut res = self
            .job
            .txn_revalidate_roots(&root_specs, slices)
            .await
            .map_err(refused)?;
        // One receipt for each root and each boundary that held: however the flush
        // ends, the arena frees them one a step.
        let receipts = Receipts(core::mem::take(&mut res.receipts), self.job.arena().clone());

        let mut dirty_emit: Vec<SlotId> = core::mem::take(&mut self.releafed);
        let mut dirty_seen = FlushMarks(NodeMarks::default(), self.job.arena().clone());
        for index in 0..dirty_emit.len() {
            // A replaced leaf was measured again: its first line is read anew.
            if index % 32 == 0 {
                slices.charge().await;
            }
            let slot = dirty_emit[index];
            dirty_seen.0.insert(slot_key(slot));
            let first = self
                .nodes
                .get(&slot_key(slot))
                .and_then(|meta| meta.first_line.as_ref());
            if let Some(first) = first.map(|cell| cell.get()) {
                if self.nodes.find(&slot_key(slot)).unwrap().first_baseline != first {
                    self.save_meta(slot);
                    self.nodes.find_mut(&slot_key(slot)).unwrap().first_baseline = first;
                }
            }
        }
        let mut any_moved = false;
        // Every removal first, of every receipt and of every layout that lost its
        // root: a box that left one layout for another is inserted by the other's
        // receipt, whichever comes first.
        let removals = receipts.0.iter().flat_map(|(_, _, receipt)| &receipt.ops);
        let removals = removals.map(|op| match *op {
            ReceiptOp::Remove { key } => Some(key),
            _ => None,
        });
        for (i, key) in res
            .retired
            .iter()
            .copied()
            .map(Some)
            .chain(removals)
            .enumerate()
        {
            if i % 32 == 0 {
                slices.charge().await;
            }
            let Some(key) = key else { continue };
            let Some(slot) = self.scene_slot(key) else {
                continue;
            };
            self.save_meta(slot);
            if let Some(meta) = self.nodes.find_mut(&slot_key(slot)) {
                meta.participates = false;
                meta.size = LayoutSize::default();
                meta.placed_offset = LayoutPoint::default();
                meta.placed_parent = None;
                meta.baseline = LayoutUnit::ZERO;
                meta.scroll = None;
            }
            self.set_abs(slot, false);
            if dirty_seen.0.insert(slot_key(slot)) {
                dirty_emit.push(slot);
            }
        }
        for (receipt_root, is_layout_root, receipt) in &receipts.0 {
            let (receipt_root, is_layout_root) = (*receipt_root, *is_layout_root);
            // Inserts, updates, replacements.
            for (i, op) in receipt.ops.iter().enumerate() {
                if i % 32 == 0 {
                    slices.charge().await;
                }
                let (slot, moved) = self.apply_geometry_op(op, receipt_root, is_layout_root);
                any_moved |= moved;
                if let Some(slot) = slot {
                    if dirty_seen.0.insert(slot_key(slot)) {
                        dirty_emit.push(slot);
                    }
                }
            }
        }
        if any_moved {
            for (i, &slot) in self.abs_nodes.iter().enumerate() {
                if i % 32 == 0 {
                    slices.charge().await;
                }
                if dirty_seen.0.insert(slot_key(slot)) {
                    dirty_emit.push(slot);
                }
            }
        }
        for (i, slot) in dirty_emit.into_iter().enumerate() {
            if i % 32 == 0 {
                slices.charge().await;
            }
            let offset = self.dom_offset(slot);
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            // A box that is not laid out is published as a row begins: no frame.
            let delta = if meta.participates {
                LayoutDelta {
                    id: slot,
                    rect: Rect {
                        x: offset.x.raw(),
                        y: offset.y.raw(),
                        width: meta.size.width.raw(),
                        height: meta.size.height.raw(),
                    },
                    baseline: meta.baseline.raw().clamp(0, meta.size.height.raw()),
                    first_line: meta.first_baseline,
                    participates: true,
                    scroll: meta.scroll.as_deref().copied(),
                }
            } else {
                LayoutDelta {
                    id: slot,
                    rect: Rect::default(),
                    baseline: 0,
                    first_line: 0,
                    participates: false,
                    scroll: None,
                }
            };
            if meta.last_delta != Some(delta) {
                self.save_meta(slot);
                self.nodes.find_mut(&slot_key(slot)).unwrap().last_delta = Some(delta);
                emit(delta)?;
            }
        }
        Ok(DriverStats {
            solver_work: u64::from(res.spent),
            nodes_revalidated: u64::from(res.nodes_revalidated),
            full_roots: u64::from(res.full_roots),
            short_circuits: u64::from(res.short_circuits),
            child_questions: u64::from(res.child_questions),
            #[cfg(debug_assertions)]
            measured_leaf_questions: u64::from(res.measured_leaf_questions),
            host_measurements: self.asked.get(),
        })
    }
}

struct FlushMarks(NodeMarks, FragmentArena);
impl Drop for FlushMarks {
    fn drop(&mut self) {
        self.0.reclaim(&self.1);
    }
}

struct Receipts(Vec<(NodeKey, bool, LayoutReceipt)>, FragmentArena);
impl Drop for Receipts {
    fn drop(&mut self) {
        self.1.retire_values(core::mem::take(&mut self.0));
    }
}

impl Drop for CoreLayoutDriver {
    fn drop(&mut self) {
        drop(self.detach());
    }
}

pub use modal::{
    driver_grid_rows_buttons_without_inline, driver_grid_rows_without_inline,
    driver_rows_buttons_without_inline, driver_rows_without_inline,
};

pub mod terminal;
