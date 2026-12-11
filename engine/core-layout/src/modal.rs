//! Out-of-flow native modal dialog containing blocks (`HostBlock { width: Is(W), height: Fit(H) }`).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// `driver_flex_without_inline` for a plan no flex container of which is a column: it
/// links nothing that lays a column out again from the layout it kept.
pub fn driver_rows_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    reg.flex = exact_layout_flex::measured_row_factory;
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// `driver_flex_buttons_without_inline` for a plan no flex container of which is a column.
pub fn driver_rows_buttons_without_inline() -> Box<dyn LayoutDriver> {
    rows_with_buttons(false)
}

/// `driver_grid_flex_without_inline` for a plan no flex container of which is a column.
pub fn driver_grid_rows_without_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory_with_measured_leaves);
    reg.flex = exact_layout_flex::measured_row_factory;
    table::register_grid_and_table(&mut reg);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// `driver_all_without_inline` for a plan no flex container of which is a column.
pub fn driver_grid_rows_buttons_without_inline() -> Box<dyn LayoutDriver> {
    rows_with_buttons(true)
}

#[inline(always)]
fn rows_with_buttons(grid: bool) -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let reg = with_buttons(
        exact_layout_block::block_factory_with_measured_leaves,
        Some(exact_layout_flex::measured_row_factory),
        grid,
        buttons.clone(),
    );
    Box::new(CoreLayoutDriver::new(reg, Some(buttons)))
}

/// The box a root is laid out in: its viewport, positioned so that it is the containing
/// block of a box with no positioned box above it.
pub(crate) fn viewport_style(space: Constraints) -> BoxStyle {
    let px = |units: i32| LengthValue::Px(units as f32 / 64.);
    BoxStyle {
        display: Display::Block,
        position: Position::Relative,
        size: [px(space.width), px(space.height)],
        ..Default::default()
    }
}

impl CoreLayoutDriver {
    /// Apply native modal-dialog `HostBlock { width: Is(W), height: Fit(H) }` rules to `out`.
    pub(crate) fn apply_dialog_style(&self, out: &mut BoxStyle) {
        if out.position == Position::Static {
            out.position = Position::Relative;
        }
        out.inset[0] = LengthValue::Auto;
        out.inset[2] = LengthValue::Auto;
        if matches!(out.margin[0], LengthValue::Auto) {
            out.margin[0] = LengthValue::Px(0.);
        }
        if matches!(out.margin[2], LengthValue::Auto) {
            out.margin[2] = LengthValue::Px(0.);
        }
        if matches!(out.size[1], LengthValue::Auto) {
            let h = self.viewport_space.height as f32 / 64.;
            let edges_v = if out.box_sizing == BoxSizing::ContentBox {
                let w = self.viewport_space.width as f32 / 64.;
                let resolve = |l: LengthValue| match l {
                    LengthValue::Px(n) => n,
                    LengthValue::AuthoredPercent(p) => p.fraction() as f32 * w,
                    LengthValue::Percent(p) => p * w,
                    _ => 0.,
                };
                resolve(out.padding[0])
                    + resolve(out.padding[2])
                    + out.border.top.to_f64() as f32
                    + out.border.bottom.to_f64() as f32
            } else {
                0.
            };
            let limit = (h - edges_v).max(0.);
            out.max_size[1] = match out.max_size[1] {
                LengthValue::Px(own) => LengthValue::Px(own.min(limit)),
                LengthValue::AuthoredPercent(p) => {
                    LengthValue::Px(((p.fraction() as f32) * h).min(limit))
                }
                LengthValue::Percent(p) => LengthValue::Px((p * h).min(limit)),
                _ => LengthValue::Px(limit),
            };
        }
    }

    /// Apply HTML top-layer popover `HostBlock { width: Fit(W), height: Fit(H) }` rules.
    pub(crate) fn apply_popover_style(&self, out: &mut BoxStyle) {
        out.position = Position::Absolute;
        out.inset = [LengthValue::Auto; 4];
        for side in [0, 1, 2, 3] {
            if matches!(out.margin[side], LengthValue::Auto) {
                out.margin[side] = LengthValue::Px(0.);
            }
        }
        let vp = [
            self.viewport_space.width as f32 / 64.,
            self.viewport_space.height as f32 / 64.,
        ];
        for axis in 0..2 {
            if matches!(out.size[axis], LengthValue::Auto) {
                let limit = vp[axis].max(0.);
                out.max_size[axis] = match out.max_size[axis] {
                    LengthValue::Px(own) => LengthValue::Px(own.min(limit)),
                    LengthValue::AuthoredPercent(p) => {
                        LengthValue::Px(((p.fraction() as f32) * vp[axis]).min(limit))
                    }
                    LengthValue::Percent(p) => LengthValue::Px((p * vp[axis]).min(limit)),
                    _ => LengthValue::Px(limit),
                };
            }
        }
    }

    pub(crate) fn styled_for(
        &mut self,
        id: SlotId,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) -> Result<(Rc<ComputedStyle>, Rc<BoxStyle>), CoreFault> {
        if self.covered.contains(&id) {
            return Ok((
                Rc::new(style.clone()),
                Rc::new(BoxStyle {
                    display: Display::None,
                    ..Default::default()
                }),
            ));
        }
        self.styled(kind, style)
    }

    pub(crate) fn apply_covered(&mut self, id: SlotId, covered: bool) -> Result<(), CoreFault> {
        let present = self.covered.contains(&id);
        if present == covered {
            return Ok(());
        }
        if self.txn_active && self.covered_before.is_none() {
            self.covered_before = Some(self.covered.clone());
        }
        if covered {
            self.covered.insert(id);
        } else {
            self.covered.remove(&id);
        }
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        let (Some(key), kind, style) = (meta.key, meta.kind, meta.style.clone()) else {
            return Ok(());
        };
        let (_, box_style) = self.styled_for(id, kind, &style)?;
        self.job.txn_set_shared_style(key, box_style);
        Ok(())
    }

    pub(crate) fn set_viewport_space(&mut self, space: Constraints) {
        if self.viewport_space != space {
            if self.txn_active && self.viewport_space_before.is_none() {
                self.viewport_space_before = Some(self.viewport_space);
            }
            self.viewport_space = space;
        }
        if let Some(held) = self.env.as_deref_mut() {
            let vp = [space.width as f32 / 64., space.height as f32 / 64.];
            if held.viewport != vp {
                if self.txn_active && self.env_before.is_none() {
                    self.env_before = Some(Some(Box::new(*held)));
                }
                held.viewport = vp;
            }
        }
    }

    /// Update every out-of-flow modal dialog viewport when the document viewport resizes.
    pub(crate) fn resize_modal_blocks(&mut self, space: Constraints) -> Result<(), CoreFault> {
        self.set_viewport_space(space);
        let modals: Vec<SlotId> = self
            .roots
            .iter()
            .copied()
            .filter(|&slot| {
                self.nodes
                    .find(&slot_key(slot))
                    .is_some_and(|m| m.kind.is_top_layer() && m.parent.is_some())
            })
            .collect();
        for slot in modals {
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            let (kind, key, viewport, style) =
                (meta.kind, meta.key, meta.viewport(), meta.style.clone());
            self.save_meta(slot);
            self.nodes
                .find_mut(&slot_key(slot))
                .unwrap()
                .root_mut()
                .space = Some(space);
            if let Some(viewport) = viewport {
                self.job.txn_set_style(viewport, viewport_style(space));
            }
            if let Some(key) = key {
                let (_, box_style) = self.styled_for(slot, kind, &style)?;
                self.job.txn_set_shared_style(key, box_style);
            }
        }
        Ok(())
    }

    /// Reparent a mounted non-root box when its kind enters or leaves a top-layer kind.
    pub(crate) fn reparent_modal(
        &mut self,
        id: SlotId,
        key: NodeKey,
        old_kind: LayoutKind,
        new_kind: LayoutKind,
    ) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        let Some(parent) = meta.parent else {
            return Ok(());
        };
        if !old_kind.is_top_layer() && new_kind.is_top_layer() {
            let space = self.viewport_space;
            let viewport = self.job.txn_insert(None, viewport_style(space));
            self.job.txn_reparent(key, viewport, 0);
            let meta = self.nodes.find_mut(&slot_key(id)).unwrap();
            meta.root = NodeMeta::root(Some(space), Some(viewport));
            if !self.roots.contains(&id) {
                self.roots.push(id);
                if self.txn_active {
                    self.undo.push(DriverUndo::RootAdded(id));
                }
            }
        } else if old_kind.is_top_layer() && !new_kind.is_top_layer() {
            let old_vp = meta.viewport();
            let parent_key = self.key_of(parent).ok_or(CoreFault::StaleSlot)?;
            let at = self.job.tree().children(parent_key).len();
            self.job.txn_reparent(key, parent_key, at);
            if let Some(vp) = old_vp {
                self.job.txn_remove_begin(vp);
                let removed = self.job.txn_remove_step();
                debug_assert!(removed, "a modal viewport holds one box");
            }
            self.nodes.find_mut(&slot_key(id)).unwrap().root = None;
            if let Some(at) = self.roots.iter().position(|&r| r == id) {
                self.roots.remove(at);
                if self.txn_active {
                    self.undo.push(DriverUndo::RootRemoved { slot: id, at });
                }
            }
        }
        Ok(())
    }

    pub(crate) fn dom_offset(&self, slot: SlotId) -> LayoutPoint {
        let Some(meta) = self.nodes.find(&slot_key(slot)) else {
            return LayoutPoint::default();
        };
        let Some(parent) = meta.parent else {
            return meta.placed_offset;
        };
        if meta.viewport().is_some() {
            let mut origin = LayoutPoint::default();
            let mut cur = Some(parent);
            while let Some(p) = cur {
                let Some(pm) = self.nodes.find(&slot_key(p)) else {
                    break;
                };
                let step = self.dom_offset(p);
                origin = LayoutPoint {
                    x: origin.x + step.x,
                    y: origin.y + step.y,
                };
                if pm.viewport().is_some() {
                    break;
                }
                cur = pm.parent;
            }
            return LayoutPoint {
                x: meta.placed_offset.x - origin.x,
                y: meta.placed_offset.y - origin.y,
            };
        }
        let dom_parent_key = self.key_of(parent);
        if meta.placed_parent == dom_parent_key {
            return meta.placed_offset;
        }
        if let Some(anon) = self.table_anon_offset(meta.placed_parent, parent) {
            return LayoutPoint {
                x: meta.placed_offset.x + anon.x,
                y: meta.placed_offset.y + anon.y,
            };
        }
        let mut sum_x: i64 = 0;
        let mut sum_y: i64 = 0;
        let mut cur = meta.parent;
        while let Some(p_slot) = cur {
            let Some(p_meta) = self.nodes.find(&slot_key(p_slot)) else {
                break;
            };
            if p_meta.key == meta.placed_parent {
                break;
            }
            let at = if p_meta.parent.is_none() || p_meta.viewport().is_some() {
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

    pub(crate) fn scene_slot(&self, key: SceneKey) -> Option<SlotId> {
        if key.1 != 0 || key.0.is_anonymous_text() {
            return None;
        }
        self.key_to_slot.find(&key.0).copied()
    }

    pub(crate) fn apply_geometry_op(
        &mut self,
        op: &ReceiptOp,
        root: NodeKey,
        layout_root: bool,
    ) -> (Option<SlotId>, bool) {
        // A boundary receipt changes its contents. Its placement belongs to the parent.
        let place = |key: SceneKey| layout_root || key.0 != root;
        let (key, geometry, placement) = match op {
            ReceiptOp::Insert { key, record } => (
                *key,
                Some(&record.geometry),
                place(*key).then_some((record.placement.parent, record.placement.offset)),
            ),
            ReceiptOp::Update { key, geometry } => (*key, Some(geometry), None),
            ReceiptOp::Replace {
                key,
                parent,
                offset,
            } if place(*key) => (*key, None, Some((*parent, *offset))),
            _ => return (None, false),
        };
        let Some(slot) = self.scene_slot(key) else {
            let moved = self.table_record_anon_placement(key.0, placement.map(|(_, o)| o));
            return (None, moved && placement.is_some());
        };
        self.save_meta(slot);
        if let (Some(geometry), Some(meta)) = (geometry, self.nodes.find_mut(&slot_key(slot))) {
            meta.participates = true;
            meta.size = geometry.size;
            meta.baseline = geometry.baselines.first.unwrap_or(geometry.size.height);
            meta.scroll = scroll_bounds(geometry.scroll.as_deref().copied()).map(Box::new);
            meta.first_baseline = meta.first_line.as_ref().map_or(0, |c| c.get());
        }
        if let Some(geometry) = geometry {
            self.record_inline_lines(slot, geometry.lines);
        }
        if let Some((parent, offset)) = placement {
            self.place(slot, parent.map(|(k, _)| k), offset);
        }
        (Some(slot), placement.is_some())
    }
}

pub(crate) fn scroll_bounds(scroll: Option<ScrollGeometry>) -> Option<ScrollBounds> {
    scroll.map(|s| ScrollBounds {
        left: s.port.x.raw(),
        top: s.port.y.raw(),
        width: s.port.width.raw(),
        height: s.port.height.raw(),
        overflow_bottom: s.overflow.y.raw().saturating_add(s.overflow.height.raw()),
    })
}

/// A solver's refusal under the name the author reads.
pub(crate) fn refused(refusal: LayoutRefusal) -> CoreFault {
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
