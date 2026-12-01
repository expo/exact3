//! Persistent LLP 1186 layout driver for `exact-core`.
//!
//! Each `CoreSession` owns one `CoreLayoutDriver` backed by a persistent
//! `exact_layout::LayoutJob`. Style, text and structural edits apply locally
//! inside the driver's transaction; `flush` revalidates only up to the lowest
//! unchanged relayout boundary and emits `LayoutDelta`s only for changed boxes.
#![forbid(unsafe_code)]
use exact_core::{
    layout_seam::{
        font_size, Constraints, DriverStats, LayoutDelta, LayoutDriver, LayoutKind,
        LayoutRefusalKey, Rect, ScrollBounds, TextSource,
    },
    style_ir::ComputedStyle,
    CoreFault, SlotId,
};
use exact_layout::*;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
};

mod convert;
mod leaf;
mod state;
use leaf::CoreLeaf;

type ButtonMap = Rc<RefCell<HashMap<NodeKey, (bool, Solver)>>>;

/// Block-only driver without inline text shaping (links `exact-layout` + `exact-layout-block`
/// block flow only; zero `exact-text`, zero `flex`, zero `grid`, zero `ButtonFrame`).
pub fn driver_block_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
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
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
    exact_layout_flex::register_flex(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + `ButtonFrame` driver without inline text shaping or flex/grid.
pub fn driver_block_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_without_inline,
        false,
        false,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// Block + flex + `ButtonFrame` driver without inline text shaping.
pub fn driver_flex_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_without_inline,
        true,
        false,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// Block + grid driver without inline text shaping, flex or `ButtonFrame`.
pub fn driver_grid_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
    exact_layout_grid::register_grid(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + grid + flex driver without inline text shaping or `ButtonFrame`.
pub fn driver_grid_flex_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_without_inline);
    exact_layout_flex::register_flex(&mut reg);
    exact_layout_grid::register_grid(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block + grid + `ButtonFrame` driver without inline text shaping or flex.
pub fn driver_grid_buttons_without_inline() -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_without_inline,
        false,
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
        exact_layout_block::block_factory_without_inline,
        true,
        true,
        buttons.clone(),
    );
    CoreLayoutDriver::new(reg, Some(buttons))
}

fn with_buttons(
    block: SolverFactory,
    flex: bool,
    grid: bool,
    buttons: ButtonMap,
) -> SolverRegistry {
    let mut reg = SolverRegistry::new(block);
    if flex {
        exact_layout_flex::register_flex(&mut reg);
    }
    if grid {
        exact_layout_grid::register_grid(&mut reg);
    }
    let flex_factory = reg.flex;
    let grid_factory = reg.grid;
    reg = reg.with_configured_factory(move |q| {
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
    });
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
    text: Box<str>,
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

pub struct CoreLayoutDriver {
    job: LayoutJob,
    key_to_slot: HashMap<NodeKey, SlotId>,
    /// A record is held apart from the table, whose spare room is then a pointer wide.
    nodes: HashMap<SlotId, Box<NodeMeta>>,
    roots: Vec<SlotId>,
    /// The boxes whose containing block is not their parent: the frame of each is
    /// re-read when a box moves, because a box between the two may have.
    abs_nodes: BTreeSet<SlotId>,
    buttons: Option<ButtonMap>,
    measurer: Rc<RefCell<TextSource>>,
    asked: Rc<Cell<u64>>,
    txn_active: bool,
    /// Leaves replaced since the last flush, published again whatever the receipts
    /// name: a first line can move while its box does not.
    releafed: Vec<SlotId>,
    undo: Vec<DriverUndo>,
    meta_saved: HashSet<SlotId>,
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
}

impl CoreLayoutDriver {
    /// A bulk turn's undo log gives back what the turn grew it to; a small turn's is
    /// kept for the next.
    fn release_scratch(&mut self) {
        const KEPT: usize = 64;
        if self.undo.capacity() > KEPT {
            self.undo = Vec::new();
        }
        if self.meta_saved.capacity() > KEPT {
            self.meta_saved = HashSet::new();
        }
    }

    fn new(registry: SolverRegistry, buttons: Option<ButtonMap>) -> Self {
        Self {
            job: LayoutJob::empty(1, 1, registry),
            key_to_slot: HashMap::new(),
            nodes: HashMap::new(),
            roots: Vec::new(),
            abs_nodes: BTreeSet::new(),
            buttons,
            measurer: Rc::new(RefCell::new(TextSource::default())),
            asked: Rc::new(Cell::new(0)),
            txn_active: false,
            releafed: Vec::new(),
            undo: Vec::new(),
            meta_saved: HashSet::new(),
            styled: Vec::new(),
            styled_before: None,
            captions: Vec::new(),
            captions_before: None,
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
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        parent: Option<NodeKey>,
        space: Constraints,
    ) -> Result<NewBox, CoreFault> {
        let (shared, box_style) = self.styled(kind, style)?;
        let viewport = parent
            .is_none()
            .then(|| self.job.txn_insert(None, viewport_style(space)));
        let key = self
            .job
            .txn_insert_shared(parent.or(viewport), box_style.clone());
        let mut first_line = None;
        if Self::is_measured_leaf(kind) {
            let (leaf, cell) = self.make_leaf(kind, style, text);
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
        let Some(meta) = self.nodes.get(&slot).filter(|meta| meta.is_caption) else {
            return Ok(());
        };
        let (kind, style, text) = (meta.kind, meta.style.clone(), meta.text.clone());
        let space = meta.root_space().unwrap_or_default();
        self.save_meta(slot);
        let (key, viewport, shared, first_line) =
            self.new_box(kind, &style, &text, parent, space)?;
        self.key_to_slot.insert(key, slot);
        if self.txn_active {
            self.undo.push(DriverUndo::Keyed(key));
        }
        let meta = self.nodes.get_mut(&slot).unwrap();
        (meta.key, meta.is_caption, meta.style) = (Some(key), false, shared);
        meta.first_line = first_line;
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
        if kind != LayoutKind::Button {
            for caption in self.take_captions(slot) {
                self.uncaption(caption, Some(key))?;
            }
        }
        Ok(())
    }

    /// Keep a box's record as it stood before the turn first changed it. A box the turn
    /// inserted keeps none: undoing the insertion drops it.
    fn save_meta(&mut self, slot: SlotId) {
        if !self.txn_active || !self.meta_saved.insert(slot) {
            return;
        }
        if let Some(old) = self.nodes.get(&slot).cloned() {
            self.undo.push(DriverUndo::Meta { slot, old });
        }
    }

    /// The solvers' key of a slot's box; a caption has none.
    fn key_of(&self, slot: SlotId) -> Option<NodeKey> {
        self.nodes.get(&slot).and_then(|meta| meta.key)
    }

    /// Record where the solver placed a box, and whether that is in its parent.
    fn place(&mut self, slot: SlotId, placed_parent: Option<NodeKey>, offset: LayoutPoint) {
        let Some(meta) = self.nodes.get_mut(&slot) else {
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

    fn is_measured_leaf(kind: LayoutKind) -> bool {
        kind.is_text() || kind == LayoutKind::Button
    }

    fn make_leaf(
        &self,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
    ) -> (Rc<dyn MeasureLeaf>, Rc<Cell<i32>>) {
        let leaf = CoreLeaf::new(
            kind,
            text.to_owned(),
            font_size(kind, style),
            self.measurer.clone(),
            self.asked.clone(),
        );
        let first_line = leaf.first_line.clone();
        (Rc::new(leaf), first_line)
    }

    /// A box's computed style and the solvers' style of it, each shared with the boxes
    /// of its kind styled alike among the last few styled: the rows of a list hold one
    /// of each between them, and a style is converted once.
    fn styled(
        &mut self,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) -> Result<(Rc<ComputedStyle>, Rc<BoxStyle>), CoreFault> {
        const KEPT: usize = 8;
        let same = |(k, computed, _): &(LayoutKind, Rc<ComputedStyle>, _)| {
            *k == kind && **computed == *style
        };
        if self.txn_active && self.styled_before.is_none() {
            self.styled_before = Some(self.styled.clone());
        }
        if let Some(at) = self.styled.iter().position(same) {
            let found = self.styled.remove(at);
            self.styled.push(found);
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

    fn dom_offset(&self, slot: SlotId) -> LayoutPoint {
        let Some(meta) = self.nodes.get(&slot) else {
            return LayoutPoint::default();
        };
        let Some(parent) = meta.parent else {
            // A root is placed by the solvers in its viewport box.
            return meta.placed_offset;
        };
        let dom_parent_key = self.key_of(parent);
        if meta.placed_parent == dom_parent_key {
            return meta.placed_offset;
        }
        // Out-of-flow box placed in a higher containing block `cb`:
        // convert from containing-block-relative offset to DOM-parent-relative offset.
        let mut sum_x: i64 = 0;
        let mut sum_y: i64 = 0;
        let mut cur = meta.parent;
        while let Some(p_slot) = cur {
            let Some(p_meta) = self.nodes.get(&p_slot) else {
                break;
            };
            if p_meta.key == meta.placed_parent {
                break;
            }
            let at = if p_meta.parent.is_none() {
                self.dom_offset(p_slot)
            } else {
                p_meta.placed_offset
            };
            sum_x += i64::from(at.x.raw());
            sum_y += i64::from(at.y.raw());
            if p_meta.placed_parent == meta.placed_parent {
                break;
            }
            cur = p_meta.parent;
        }
        LayoutPoint {
            x: LayoutUnit::from_raw((i64::from(meta.placed_offset.x.raw()) - sum_x) as i32),
            y: LayoutUnit::from_raw((i64::from(meta.placed_offset.y.raw()) - sum_y) as i32),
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

/// The box a root is laid out in: its viewport, positioned so that it is the containing
/// block of a box with no positioned box above it. The solvers place the root in it by
/// the root's margins and insets; the viewport is left-to-right whatever the root
/// declares, a box's own direction ordering its content and not placing it.
fn viewport_style(space: Constraints) -> BoxStyle {
    let px = |units: i32| LengthValue::Px(units as f32 / 64.);
    BoxStyle {
        display: Display::Block,
        position: Position::Relative,
        size: [px(space.width), px(space.height)],
        ..Default::default()
    }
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
    fn begin(&mut self) {
        self.job.begin_txn();
        self.txn_active = true;
        self.releafed.clear();
        self.undo.clear();
        self.meta_saved.clear();
    }

    fn commit(&mut self) {
        self.job.commit_txn();
        self.txn_active = false;
        self.styled_before = None;
        self.captions_before = None;
        self.undo.clear();
        self.meta_saved.clear();
        self.release_scratch();
    }

    fn rollback(&mut self) -> u64 {
        let replayed = self.job.rollback_txn() + self.undo.len();
        for item in self.undo.drain(..).rev() {
            match item {
                DriverUndo::Insert {
                    slot,
                    key,
                    was_root,
                    was_abs,
                } => {
                    self.nodes.remove(&slot);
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
                    self.nodes.insert(slot, old);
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
                    self.nodes.insert(slot, old);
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
        self.txn_active = false;
        self.meta_saved.clear();
        // A leaf the turn replaced is put back: nothing is to be published again.
        self.releafed.clear();
        if let Some(styled) = self.styled_before.take() {
            self.styled = styled;
        }
        if let Some(captions) = self.captions_before.take() {
            self.captions = captions;
        }
        self.release_scratch();
        replayed as u64
    }

    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        root_space: Option<Constraints>,
    ) -> Result<(), CoreFault> {
        let is_caption = parent
            .and_then(|p| self.nodes.get(&p))
            .is_some_and(|p| p.kind == LayoutKind::Button || p.is_caption);
        if is_caption {
            let meta = NodeMeta {
                key: None,
                parent,
                kind,
                style: Rc::new(style.clone()),
                text: text.into(),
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
            self.nodes.insert(id, Box::new(meta));
            if self.txn_active {
                self.meta_saved.insert(id);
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
            return Ok(());
        }
        let parent_key = parent
            .map(|p| self.key_of(p).ok_or(CoreFault::StaleSlot))
            .transpose()?;
        let space = root_space.unwrap_or_default();
        let (key, viewport, shared, first_line) =
            self.new_box(kind, style, text, parent_key, space)?;
        let was_root = parent.is_none();
        if was_root {
            self.roots.push(id);
        }
        self.key_to_slot.insert(key, id);
        self.nodes.insert(
            id,
            Box::new(NodeMeta {
                key: Some(key),
                parent,
                kind,
                style: shared,
                text: text.into(),
                root: NodeMeta::root(root_space, viewport),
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
            self.meta_saved.insert(id);
            self.undo.push(DriverUndo::Insert {
                slot: id,
                key: Some(key),
                was_root,
                was_abs: false,
            });
        }
        Ok(())
    }

    fn unmount(&mut self, id: SlotId) -> Result<(), CoreFault> {
        let Some(old) = self.nodes.remove(&id) else {
            return Ok(());
        };
        let root_at = self.roots.iter().position(|&r| r == id);
        if let Some(at) = root_at {
            self.roots.remove(at);
        }
        let was_abs = self.abs_nodes.remove(&id);
        let mut old_button = None;
        if let Some(key) = old.key {
            self.key_to_slot.remove(&key);
            if let Some(b) = &self.buttons {
                old_button = b.borrow_mut().remove(&key);
            }
            let orphaned = self.job.txn_remove_one(key);
            if let Some(viewport) = old.viewport() {
                self.job.txn_remove_one(viewport);
            }
            for child_key in orphaned {
                if let Some(&child_slot) = self.key_to_slot.get(&child_key) {
                    self.save_meta(child_slot);
                    // A box left without a parent is a root in a viewport of its own.
                    let style = self.job.tree().style(child_key).clone();
                    let mut kind = LayoutKind::Container;
                    let mut space = Constraints::default();
                    if let Some(cm) = self.nodes.get(&child_slot) {
                        (kind, space) = (cm.kind, cm.root_space().unwrap_or_default());
                    }
                    let viewport = viewport_style(space);
                    let viewport = self.job.txn_insert(None, viewport);
                    self.job.txn_reparent(child_key, viewport, 0);
                    if let Some(cm) = self.nodes.get_mut(&child_slot) {
                        cm.parent = None;
                        cm.root_mut().viewport = Some(viewport);
                    }
                    self.update_button_registration(child_key, kind, &style);
                    if !self.roots.contains(&child_slot) {
                        self.roots.push(child_slot);
                        if self.txn_active {
                            self.undo.push(DriverUndo::RootAdded(child_slot));
                        }
                    }
                }
            }
        }
        // A caption leaves its button's list; the captions of a box removed become
        // roots, as the core makes them.
        if old.is_caption {
            self.captions_mut().retain(|&(_, c)| c != id);
        }
        let captions = self.take_captions(id);
        if self.txn_active {
            self.undo.push(DriverUndo::Remove {
                slot: id,
                old,
                root_at,
                was_abs,
                old_button,
            });
        }
        for caption in captions {
            self.uncaption(caption, None)?;
        }
        Ok(())
    }

    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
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
        let Some(meta) = self.nodes.get(&id) else {
            return Ok(());
        };
        if meta.is_caption {
            self.save_meta(id);
            self.nodes.get_mut(&id).unwrap().style = Rc::new(style.clone());
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let kind = meta.kind;
        let font_changed =
            Self::is_measured_leaf(kind) && font_size(kind, &meta.style) != font_size(kind, style);
        let text_copy = if font_changed {
            Some(meta.text.clone())
        } else {
            None
        };
        self.save_meta(id);
        let (shared, box_style) = self.styled(kind, style)?;
        self.nodes.get_mut(&id).unwrap().style = shared;
        self.update_button_registration(key, kind, &box_style);
        let display = self.job.tree().style(key).display;
        let redisplayed = display != box_style.display;
        self.job.txn_set_shared_style(key, box_style);
        if redisplayed && self.buttons.is_some() {
            // A button box is sized by a rule its parent's display selects.
            for child in self.job.tree().children(key).to_vec() {
                let slot = self.key_to_slot.get(&child);
                let button = slot.and_then(|slot| self.nodes.get(slot));
                if button.is_some_and(|meta| meta.kind == LayoutKind::ButtonBox) {
                    let style = self.job.tree().style(child).clone();
                    self.update_button_registration(child, LayoutKind::ButtonBox, &style);
                    self.job.mark_dirty(child);
                }
            }
        }
        if let Some(text) = text_copy {
            let (leaf, cell) = self.make_leaf(kind, style, &text);
            self.job.txn_set_leaf(key, Some(leaf));
            self.nodes.get_mut(&id).unwrap().first_line = Some(cell);
            self.releafed.push(id);
        }
        Ok(())
    }

    fn set_text(&mut self, id: SlotId, text: &str) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.get(&id) else {
            return Ok(());
        };
        if &*meta.text == text {
            return Ok(());
        }
        if meta.is_caption {
            self.save_meta(id);
            self.nodes.get_mut(&id).unwrap().text = text.into();
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let kind = meta.kind;
        let style = meta.style.clone();
        self.save_meta(id);
        self.nodes.get_mut(&id).unwrap().text = text.into();
        if Self::is_measured_leaf(kind) {
            let (leaf, cell) = self.make_leaf(kind, &style, text);
            self.job.txn_set_leaf(key, Some(leaf));
            self.nodes.get_mut(&id).unwrap().first_line = Some(cell);
            self.releafed.push(id);
        }
        Ok(())
    }

    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.get(&id) else {
            return Ok(());
        };
        if meta.kind == kind {
            return Ok(());
        }
        if meta.is_caption {
            self.save_meta(id);
            self.nodes.get_mut(&id).unwrap().kind = kind;
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let style = meta.style.clone();
        let text = meta.text.clone();
        self.save_meta(id);
        self.nodes.get_mut(&id).unwrap().kind = kind;
        let (_, box_style) = self.styled(kind, &style)?;
        self.update_button_registration(key, kind, &box_style);
        self.job.txn_set_shared_style(key, box_style);
        let first_line = if Self::is_measured_leaf(kind) {
            let (leaf, cell) = self.make_leaf(kind, &style, &text);
            self.job.txn_set_leaf(key, Some(leaf));
            Some(cell)
        } else {
            self.job.txn_set_leaf(key, None);
            None
        };
        self.nodes.get_mut(&id).unwrap().first_line = first_line;
        self.releafed.push(id);
        Ok(())
    }

    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.get(&id) else {
            return Ok(());
        };
        if meta.root_space() == Some(space) {
            return Ok(());
        }
        let viewport = meta.viewport();
        self.save_meta(id);
        self.nodes.get_mut(&id).unwrap().root_mut().space = Some(space);
        if let Some(viewport) = viewport {
            self.job.txn_set_style(viewport, viewport_style(space));
        }
        Ok(())
    }

    fn flush(
        &mut self,
        text: &TextSource,
        emit: &mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> Result<DriverStats, CoreFault> {
        *self.measurer.borrow_mut() = text.clone();
        self.asked.set(0);
        let mut root_specs = Vec::with_capacity(self.roots.len());
        for &slot in &self.roots {
            let Some(meta) = self.nodes.get(&slot) else {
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
        let res = self
            .job
            .txn_revalidate_roots(&root_specs, 4096)
            .map_err(refused)?;

        let mut dirty_emit: Vec<SlotId> = std::mem::take(&mut self.releafed);
        let mut dirty_seen: HashSet<SlotId> = dirty_emit.iter().copied().collect();
        for index in 0..dirty_emit.len() {
            // A replaced leaf was measured again: its first line is read anew.
            let slot = dirty_emit[index];
            let first = self
                .nodes
                .get(&slot)
                .and_then(|meta| meta.first_line.as_ref());
            if let Some(first) = first.map(|cell| cell.get()) {
                if self.nodes[&slot].first_baseline != first {
                    self.save_meta(slot);
                    self.nodes.get_mut(&slot).unwrap().first_baseline = first;
                }
            }
        }
        let mut any_moved = false;
        // Every removal first, of every receipt and of every layout that lost its
        // root: a box that left one layout for another is inserted by the other's
        // receipt, whichever comes first.
        let removals = res.receipts.iter().flat_map(|(_, _, receipt)| &receipt.ops);
        let removals = removals.filter_map(|op| match *op {
            ReceiptOp::Remove { key } => Some(key),
            _ => None,
        });
        for key in res.retired.iter().copied().chain(removals) {
            if key.1 != 0 || key.0.is_anonymous_text() {
                continue;
            }
            let Some(&slot) = self.key_to_slot.get(&key.0) else {
                continue;
            };
            self.save_meta(slot);
            if let Some(meta) = self.nodes.get_mut(&slot) {
                meta.participates = false;
                meta.size = LayoutSize::default();
                meta.placed_offset = LayoutPoint::default();
                meta.placed_parent = None;
                meta.baseline = LayoutUnit::ZERO;
                meta.scroll = None;
            }
            self.set_abs(slot, false);
            if dirty_seen.insert(slot) {
                dirty_emit.push(slot);
            }
        }
        for (receipt_root, is_layout_root, receipt) in &res.receipts {
            let (receipt_root, is_layout_root) = (*receipt_root, *is_layout_root);
            // Inserts, updates, replacements.
            for op in &receipt.ops {
                match *op {
                    ReceiptOp::Insert { key, record } => {
                        if key.1 != 0 || key.0.is_anonymous_text() {
                            continue;
                        }
                        let Some(&slot) = self.key_to_slot.get(&key.0) else {
                            continue;
                        };
                        self.save_meta(slot);
                        if let Some(meta) = self.nodes.get_mut(&slot) {
                            meta.participates = true;
                            meta.size = record.geometry.size;
                            meta.baseline = record
                                .geometry
                                .baselines
                                .first
                                .unwrap_or(record.geometry.size.height);
                            meta.scroll = scroll_bounds(record.geometry.scroll).map(Box::new);
                            meta.first_baseline = meta.first_line.as_ref().map_or(0, |c| c.get());
                        }
                        if is_layout_root || key.0 != receipt_root {
                            let parent = record.placement.parent.map(|(k, _)| k);
                            self.place(slot, parent, record.placement.offset);
                            any_moved = true;
                        }
                        if dirty_seen.insert(slot) {
                            dirty_emit.push(slot);
                        }
                    }
                    ReceiptOp::Update { key, geometry } => {
                        if key.1 != 0 || key.0.is_anonymous_text() {
                            continue;
                        }
                        let Some(&slot) = self.key_to_slot.get(&key.0) else {
                            continue;
                        };
                        self.save_meta(slot);
                        if let Some(meta) = self.nodes.get_mut(&slot) {
                            meta.participates = true;
                            meta.size = geometry.size;
                            meta.baseline =
                                geometry.baselines.first.unwrap_or(geometry.size.height);
                            meta.scroll = scroll_bounds(geometry.scroll).map(Box::new);
                            meta.first_baseline = meta.first_line.as_ref().map_or(0, |c| c.get());
                        }
                        if dirty_seen.insert(slot) {
                            dirty_emit.push(slot);
                        }
                    }
                    ReceiptOp::Replace {
                        key,
                        parent,
                        offset,
                    } => {
                        if key.1 != 0 || key.0.is_anonymous_text() {
                            continue;
                        }
                        if !is_layout_root && key.0 == receipt_root {
                            continue;
                        }
                        let Some(&slot) = self.key_to_slot.get(&key.0) else {
                            continue;
                        };
                        self.save_meta(slot);
                        self.place(slot, parent.map(|(k, _)| k), offset);
                        any_moved = true;
                        if dirty_seen.insert(slot) {
                            dirty_emit.push(slot);
                        }
                    }
                    ReceiptOp::Remove { .. } | ReceiptOp::Reorder { .. } => {}
                }
            }
        }
        if any_moved {
            for &slot in &self.abs_nodes {
                if dirty_seen.insert(slot) {
                    dirty_emit.push(slot);
                }
            }
        }
        for slot in dirty_emit {
            let offset = self.dom_offset(slot);
            let Some(meta) = self.nodes.get(&slot) else {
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
                self.nodes.get_mut(&slot).unwrap().last_delta = Some(delta);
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
