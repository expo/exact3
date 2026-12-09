//! Retained Rust node arena bridging React HostConfig batches to:
//! 1. `exact-core-layout` (`CoreLayoutDriver`, LLP 1186 incremental CSS layout)
//! 2. `exact-scene` (`Producer`, typed minimal `Revision` deltas + backpressure coalescing)

use crate::style::{resolve_style, PaintFacts, StyleInput};
use exact_core::layout_seam::{
    Constraints, DriverStats, LayoutDelta, LayoutDriver, LayoutKind, Rect, TextSource,
};
use exact_core::style_ir::ComputedStyle;
use exact_core::SlotId;
use exact_engine_api::Viewport;
use exact_scene::{
    flag, Acknowledgement, Authored, Font, Heading, Item, Kind, Label, Node, Paint, Producer,
    Revision, Role, Sides, Snapshot, Tables, Text, TextColour,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

/// Metadata props attached to a host node (testId, accessibility, field value, heading level).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostMeta {
    pub test_id: Option<String>,
    pub role: Option<String>,
    pub label: Option<String>,
    pub placeholder: Option<String>,
    pub value: Option<String>,
    pub level: Option<u32>,
    pub disabled: Option<bool>,
    pub pressable: Option<bool>,
    pub editable: Option<bool>,
    pub image_uri: Option<String>,
    pub resize_mode: Option<String>,
    pub tint_color: Option<String>,
    pub is_modal: Option<bool>,
    pub is_switch: Option<bool>,
    pub switch_on: Option<bool>,
    pub track_color_on: Option<String>,
    pub track_color_off: Option<String>,
    pub thumb_color: Option<String>,
    pub is_spinner: Option<bool>,
    pub spinner_color: Option<String>,
    pub is_horizontal: Option<bool>,
    pub number_of_lines: Option<u32>,
    pub has_on_layout: Option<bool>,
}

/// One mutation op inside a batched React commit flushed from `ibex3`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum HostOp {
    Create {
        id: u32,
        tag: String,
        style: Option<StyleInput>,
        meta: Option<HostMeta>,
        text: Option<String>,
    },
    Style {
        id: u32,
        style: Option<StyleInput>,
    },
    Props {
        id: u32,
        meta: Option<HostMeta>,
    },
    Text {
        id: u32,
        text: String,
    },
    Append {
        parent: u32,
        child: u32,
    },
    InsertBefore {
        parent: u32,
        child: u32,
        before: u32,
    },
    Remove {
        id: u32,
    },
    SetRoot {
        id: u32,
    },
}

#[derive(Clone, Debug)]
pub struct HostNode {
    pub id: u32,
    pub generation: u32,
    pub tag: String,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
    pub style_input: Option<StyleInput>,
    pub computed: ComputedStyle,
    pub paint: PaintFacts,
    pub meta: HostMeta,
    pub text: Option<String>,
    pub rect: Rect,
    pub mounted_in_layout: bool,
}

impl HostNode {
    fn slot_id(&self) -> SlotId {
        SlotId {
            slot: self.id,
            generation: self.generation,
        }
    }

    fn layout_kind(&self) -> LayoutKind {
        match self.tag.as_str() {
            "text" | "heading" => LayoutKind::Text,
            "field" | "input" => LayoutKind::Field,
            "button" => LayoutKind::ButtonBox,
            "scroll" => LayoutKind::Scroll,
            _ => LayoutKind::Container,
        }
    }

    fn scene_kind(&self) -> Kind {
        match self.tag.as_str() {
            "text" | "heading" => Kind::Text,
            "button" => Kind::Button,
            "pressable" => Kind::Pressable,
            "field" | "input" => Kind::Field,
            "scroll" => Kind::Scroll,
            _ => Kind::Box,
        }
    }

    fn scene_flags(&self) -> u32 {
        let mut flags = 0u32;
        let kind = self.scene_kind();
        if matches!(kind, Kind::Button | Kind::Pressable) || self.meta.pressable == Some(true) {
            flags |= flag::PRESSABLE | flag::FOCUSABLE;
        }
        if kind == Kind::Field || self.meta.editable == Some(true) {
            flags |= flag::EDITABLE | flag::FOCUSABLE;
        }
        if kind == Kind::Scroll {
            flags |= flag::SCROLLS;
        }
        if self.meta.disabled == Some(true) {
            flags |= flag::DISABLED;
        }
        flags
    }

    fn layout_text(&self) -> &str {
        if let Some(t) = &self.text {
            return t.as_str();
        }
        if matches!(self.tag.as_str(), "field" | "input") {
            if let Some(v) = &self.meta.value {
                if !v.is_empty() {
                    return v.as_str();
                }
            }
            if let Some(p) = &self.meta.placeholder {
                return p.as_str();
            }
        }
        ""
    }
}

/// Retained Rust tree owning `CoreLayoutDriver` + `exact_scene::Producer`.
pub struct SceneTree {
    nodes: BTreeMap<u32, HostNode>,
    roots: Vec<u32>,
    test_ids: HashMap<String, u32>,
    layout: Box<dyn LayoutDriver>,
    text_source: TextSource,
    producer: Producer,
    viewport: Viewport,
    last_layout_stats: DriverStats,
    last_layout_deltas: usize,
    unmounted_nodes: usize,
    cached_tables: Option<Tables>,
    cached_item_idx: HashMap<u32, usize>,
}

impl SceneTree {
    pub fn new(session_id: u64, viewport: Viewport) -> Result<Self, String> {
        let text_source = TextSource::default();
        let mut layout = exact_core_layout::driver_all_without_inline();
        layout.set_text_source(&text_source);
        let producer = Producer::new(session_id, 1)?;
        Ok(Self {
            nodes: BTreeMap::new(),
            roots: Vec::new(),
            test_ids: HashMap::new(),
            layout,
            text_source,
            producer,
            viewport,
            last_layout_stats: DriverStats::default(),
            last_layout_deltas: 0,
            unmounted_nodes: 0,
            cached_tables: None,
            cached_item_idx: HashMap::new(),
        })
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn last_layout_stats(&self) -> DriverStats {
        self.last_layout_stats
    }

    pub fn last_layout_deltas(&self) -> usize {
        self.last_layout_deltas
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn find_by_test_id(&self, test_id: &str) -> Option<u32> {
        self.test_ids.get(test_id).copied()
    }

    pub fn all_test_ids(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.test_ids.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub fn image_uri(&self, id: u32) -> Option<&str> {
        self.nodes
            .get(&id)
            .and_then(|n| n.meta.image_uri.as_deref())
    }

    pub fn is_scroll(&self, id: u32) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.tag == "scroll")
    }

    pub fn node_paint(&self, id: u32) -> Option<PaintFacts> {
        self.nodes.get(&id).map(|n| n.paint)
    }

    pub fn node_meta(&self, id: u32) -> Option<&HostMeta> {
        self.nodes.get(&id).map(|n| &n.meta)
    }

    pub fn layout_callbacks_due(&self) -> Vec<(u32, f32, f32, f32, f32)> {
        let mut out = Vec::new();
        for (&id, node) in &self.nodes {
            if node.meta.has_on_layout == Some(true) {
                let r = node.rect;
                out.push((
                    id,
                    r.x as f32 / 64.0,
                    r.y as f32 / 64.0,
                    r.width as f32 / 64.0,
                    r.height as f32 / 64.0,
                ));
            }
        }
        out
    }

    pub fn field_display_text(&self, id: u32) -> Option<(String, bool)> {
        let node = self.nodes.get(&id)?;
        if !matches!(node.tag.as_str(), "field" | "input") {
            return None;
        }
        if let Some(v) = &node.meta.value {
            if !v.is_empty() {
                return Some((v.clone(), false));
            }
        }
        if let Some(p) = &node.meta.placeholder {
            return Some((p.clone(), true));
        }
        Some((String::new(), false))
    }

    pub fn node_text(&self, id: u32) -> Option<String> {
        let node = self.nodes.get(&id)?;
        if let Some(t) = &node.text {
            return Some(t.clone());
        }
        if let Some(v) = &node.meta.value {
            return Some(v.clone());
        }
        let mut parts = Vec::new();
        for &c in &node.children {
            if let Some(ct) = self.node_text(c) {
                if !ct.is_empty() {
                    parts.push(ct);
                }
            }
        }
        Some(parts.join(" "))
    }

    pub fn snapshot(&self) -> &Snapshot {
        self.producer.snapshot()
    }

    pub fn take_revision(&mut self) -> Option<Revision> {
        self.producer.take()
    }

    pub fn acknowledge(&mut self, ack: &Acknowledgement) -> Result<(), String> {
        self.producer.acknowledge(ack)
    }

    pub fn refused(&mut self) {
        self.producer.refused();
    }

    /// Resize viewport, re-run layout incrementally, and publish a scene delta if any geometry changed.
    pub fn resize(&mut self, viewport: Viewport) -> Result<bool, String> {
        let constraints = Constraints::from_points(viewport.width, viewport.height)
            .ok_or_else(|| "invalid non-positive viewport".to_string())?;
        if self.roots.is_empty() {
            self.viewport = viewport;
            return Ok(false);
        }
        self.layout.begin();
        for &root_id in &self.roots {
            if let Some(node) = self.nodes.get(&root_id) {
                if node.mounted_in_layout {
                    if let Err(err) = self.layout.constrain_root(node.slot_id(), constraints) {
                        while self.layout.rollback().is_none() {}
                        return Err(format!("layout constrain_root failed: {err:?}"));
                    }
                }
            }
        }
        let delta_ids = self.flush_and_commit_layout()?;
        self.viewport = viewport;
        self.publish_scene_incremental(false, &delta_ids)
    }

    /// Rebuilds the layout driver from scratch after a layout error so subsequent batches
    /// cannot observe stale `mounted_in_layout` flags or stale `cached_tables`.
    fn resync_layout_from_arena(&mut self) {
        let mut layout = exact_core_layout::driver_all_without_inline();
        layout.set_text_source(&self.text_source);
        self.layout = layout;
        for node in self.nodes.values_mut() {
            node.mounted_in_layout = false;
        }
        self.unmounted_nodes = self.nodes.len();
        self.cached_tables = None;
        self.cached_item_idx.clear();
    }

    /// Applies one batched React commit to the retained arena, `CoreLayoutDriver`,
    /// and `exact_scene::Producer`. If a layout step fails, the layout driver is rolled
    /// back and marked for full resync from the arena on the next batch.
    pub fn apply_batch(&mut self, ops: Vec<HostOp>) -> Result<bool, String> {
        if ops.is_empty() {
            return Ok(false);
        }
        let root_constraints = Constraints::from_points(self.viewport.width, self.viewport.height)
            .ok_or_else(|| "invalid viewport".to_string())?;

        // Track what changed so we mutate CoreLayoutDriver minimally inside begin()..commit().
        let mut created: Vec<u32> = Vec::new();
        let mut removed: Vec<SlotId> = Vec::new();
        let mut style_dirty: Vec<u32> = Vec::new();
        let mut text_dirty: Vec<u32> = Vec::new();
        let mut moved: Vec<(u32, u32, Option<u32>)> = Vec::new();
        let mut touched_parents: Vec<u32> = Vec::new();
        let mut scene_dirty: Vec<u32> = Vec::new();
        let mut structure_dirty = false;

        for op in ops {
            match op {
                HostOp::Create {
                    id,
                    tag,
                    style,
                    meta,
                    text,
                } => {
                    let meta = meta.unwrap_or_default();
                    let is_heading = tag == "heading";
                    let level = meta.level.unwrap_or(1);
                    let (mut computed, paint) =
                        resolve_style(style.as_ref(), self.viewport.font, is_heading, level);
                    if tag == "scroll" {
                        computed.overflow = [1, 1];
                        if computed.limits[0][1] == exact_core::style_ir::StyleValue::Auto {
                            computed.limits[0][1] = exact_core::style_ir::StyleValue::Length(0);
                        }
                        if computed.height == exact_core::style_ir::StyleValue::Auto {
                            computed.flex_basis = exact_core::style_ir::StyleValue::Percent(10_000);
                        }
                    }
                    if let Some(tid) = &meta.test_id {
                        self.test_ids.insert(tid.clone(), id);
                    }
                    let node = HostNode {
                        id,
                        generation: 1,
                        tag,
                        parent: None,
                        children: Vec::new(),
                        style_input: style,
                        computed,
                        paint,
                        meta,
                        text,
                        rect: Rect::default(),
                        mounted_in_layout: false,
                    };
                    if let Some(prev) = self.nodes.insert(id, node) {
                        if !prev.mounted_in_layout {
                            self.unmounted_nodes = self.unmounted_nodes.saturating_sub(1);
                        }
                    }
                    self.unmounted_nodes += 1;
                    structure_dirty = true;
                    created.push(id);
                }
                HostOp::Style { id, style } => {
                    if let Some(node) = self.nodes.get_mut(&id) {
                        let was_none =
                            matches!(node.computed.display, exact_core::style_ir::Display::None);
                        let is_heading = node.tag == "heading";
                        let is_scroll = node.tag == "scroll";
                        let level = node.meta.level.unwrap_or(1);
                        let (mut computed, paint) =
                            resolve_style(style.as_ref(), self.viewport.font, is_heading, level);
                        if is_scroll {
                            computed.overflow = [1, 1];
                            if computed.limits[0][1] == exact_core::style_ir::StyleValue::Auto {
                                computed.limits[0][1] = exact_core::style_ir::StyleValue::Length(0);
                            }
                            if computed.height == exact_core::style_ir::StyleValue::Auto {
                                computed.flex_basis =
                                    exact_core::style_ir::StyleValue::Percent(10_000);
                            }
                        }
                        let is_none =
                            matches!(computed.display, exact_core::style_ir::Display::None);
                        if was_none != is_none {
                            structure_dirty = true;
                        }
                        node.style_input = style;
                        node.computed = computed;
                        node.paint = paint;
                        if node.mounted_in_layout {
                            style_dirty.push(id);
                        }
                        scene_dirty.push(id);
                    }
                }
                HostOp::Props { id, meta } => {
                    if let Some(node) = self.nodes.get_mut(&id) {
                        if let Some(old_tid) = &node.meta.test_id {
                            if self.test_ids.get(old_tid) == Some(&id) {
                                self.test_ids.remove(old_tid);
                            }
                        }
                        let new_meta = meta.unwrap_or_default();
                        if let Some(tid) = &new_meta.test_id {
                            self.test_ids.insert(tid.clone(), id);
                        }
                        let text_changed = node.meta.value != new_meta.value
                            || node.meta.placeholder != new_meta.placeholder;
                        let heading_level_changed =
                            node.tag == "heading" && node.meta.level != new_meta.level;
                        node.meta = new_meta;
                        if heading_level_changed {
                            let level = node.meta.level.unwrap_or(1);
                            let (computed, paint) = resolve_style(
                                node.style_input.as_ref(),
                                self.viewport.font,
                                true,
                                level,
                            );
                            node.computed = computed;
                            node.paint = paint;
                            if node.mounted_in_layout {
                                style_dirty.push(id);
                            }
                        }
                        if text_changed && node.mounted_in_layout {
                            text_dirty.push(id);
                        }
                        scene_dirty.push(id);
                    }
                }
                HostOp::Text { id, text } => {
                    if let Some(node) = self.nodes.get_mut(&id) {
                        node.text = Some(text);
                        if node.mounted_in_layout {
                            text_dirty.push(id);
                        }
                        scene_dirty.push(id);
                    }
                }
                HostOp::Append { parent, child } => {
                    structure_dirty = true;
                    touched_parents.push(parent);
                    self.detach_from_parent(child);
                    if let Some(p) = self.nodes.get_mut(&parent) {
                        p.children.push(child);
                    }
                    if let Some(c) = self.nodes.get_mut(&child) {
                        c.parent = Some(parent);
                        if c.mounted_in_layout {
                            moved.push((child, parent, None));
                        }
                    }
                }
                HostOp::InsertBefore {
                    parent,
                    child,
                    before,
                } => {
                    structure_dirty = true;
                    touched_parents.push(parent);
                    self.detach_from_parent(child);
                    if let Some(p) = self.nodes.get_mut(&parent) {
                        if let Some(pos) = p.children.iter().position(|&x| x == before) {
                            p.children.insert(pos, child);
                        } else {
                            p.children.push(child);
                        }
                    }
                    if let Some(c) = self.nodes.get_mut(&child) {
                        c.parent = Some(parent);
                        if c.mounted_in_layout {
                            moved.push((child, parent, Some(before)));
                        }
                    }
                }
                HostOp::Remove { id } => {
                    structure_dirty = true;
                    self.detach_from_parent(id);
                    self.roots.retain(|&r| r != id);
                    if let Some(old) = self.nodes.remove(&id) {
                        if let Some(tid) = &old.meta.test_id {
                            if self.test_ids.get(tid) == Some(&id) {
                                self.test_ids.remove(tid);
                            }
                        }
                        if old.mounted_in_layout {
                            removed.push(old.slot_id());
                        } else {
                            self.unmounted_nodes = self.unmounted_nodes.saturating_sub(1);
                        }
                    }
                }
                HostOp::SetRoot { id } => {
                    if !self.roots.contains(&id) {
                        self.roots.push(id);
                        structure_dirty = true;
                    }
                }
            }
        }

        // Apply layout mutations transactionally inside CoreLayoutDriver::begin() .. commit().
        self.layout.begin();

        // 1. Unmount removed nodes first.
        for slot in removed {
            if let Err(err) = poll_bool(|| self.layout.unmount(slot)) {
                while self.layout.rollback().is_none() {}
                self.resync_layout_from_arena();
                return Err(format!("layout unmount failed: {err:?}"));
            }
        }

        // 2. Mount newly created nodes in top-down preorder so parents are always mounted before children.
        let mut to_mount_order = Vec::new();
        if self.unmounted_nodes > 0 {
            for &root in &self.roots {
                self.collect_unmounted_preorder(root, &mut to_mount_order);
            }
        }
        // Keep created ids referenced in case of orphan nodes (they aren't mounted until attached).
        let _ = created;

        for id in to_mount_order {
            let (slot, parent_id, parent_slot, kind, style, text, root_space) = {
                let node = match self.nodes.get(&id) {
                    Some(n) => n,
                    None => continue,
                };
                let parent_slot = node
                    .parent
                    .and_then(|pid| self.nodes.get(&pid))
                    .map(HostNode::slot_id);
                let root_space = parent_slot.is_none().then_some(root_constraints);
                (
                    node.slot_id(),
                    node.parent,
                    parent_slot,
                    node.layout_kind(),
                    node.computed.clone(),
                    node.layout_text().to_string(),
                    root_space,
                )
            };
            if let Err(err) = poll_bool(|| {
                self.layout
                    .mount(slot, parent_slot, kind, &style, &text, root_space)
            }) {
                while self.layout.rollback().is_none() {}
                self.resync_layout_from_arena();
                return Err(format!("layout mount node {id} failed: {err:?}"));
            }
            if let Some(node) = self.nodes.get_mut(&id) {
                node.mounted_in_layout = true;
                self.unmounted_nodes = self.unmounted_nodes.saturating_sub(1);
            }
            if let Some(pid) = parent_id {
                touched_parents.push(pid);
            }
        }

        // 3. Synchronize child order in layout for every touched parent (handles combined
        //    inserts + keyed reorders in a single batch without stale sibling order).
        let _ = moved;
        touched_parents.sort_unstable();
        touched_parents.dedup();
        for pid in touched_parents {
            let (parent_slot, children_slots): (SlotId, Vec<SlotId>) = {
                let Some(parent) = self.nodes.get(&pid) else {
                    continue;
                };
                if !parent.mounted_in_layout {
                    continue;
                }
                let slots = parent
                    .children
                    .iter()
                    .filter_map(|cid| {
                        self.nodes
                            .get(cid)
                            .filter(|c| c.mounted_in_layout)
                            .map(HostNode::slot_id)
                    })
                    .collect();
                (parent.slot_id(), slots)
            };
            let mut next_slot: Option<SlotId> = None;
            for &child_slot in children_slots.iter().rev() {
                if let Err(err) = self.layout.place_before(child_slot, parent_slot, next_slot) {
                    while self.layout.rollback().is_none() {}
                    self.resync_layout_from_arena();
                    return Err(format!("layout place_before failed: {err:?}"));
                }
                next_slot = Some(child_slot);
            }
        }

        // 4. Apply style updates.
        for id in style_dirty {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            if let Err(err) = self.layout.set_style(node.slot_id(), &node.computed) {
                while self.layout.rollback().is_none() {}
                self.resync_layout_from_arena();
                return Err(format!("layout set_style failed: {err:?}"));
            }
        }

        // 5. Apply text updates.
        for id in text_dirty {
            let (slot, text) = match self.nodes.get(&id) {
                Some(n) => (n.slot_id(), n.layout_text().to_string()),
                None => continue,
            };
            if let Err(err) = poll_bool(|| self.layout.set_text(slot, &text)) {
                while self.layout.rollback().is_none() {}
                self.resync_layout_from_arena();
                return Err(format!("layout set_text failed: {err:?}"));
            }
        }

        let delta_ids = match self.flush_and_commit_layout() {
            Ok(ids) => ids,
            Err(err) => {
                self.resync_layout_from_arena();
                return Err(err);
            }
        };
        scene_dirty.extend(delta_ids);
        self.publish_scene_incremental(structure_dirty, &scene_dirty)
    }

    fn detach_from_parent(&mut self, child_id: u32) {
        let old_parent = self.nodes.get(&child_id).and_then(|n| n.parent);
        if let Some(pid) = old_parent {
            if let Some(p) = self.nodes.get_mut(&pid) {
                p.children.retain(|&c| c != child_id);
            }
        }
    }

    fn collect_unmounted_preorder(&self, id: u32, out: &mut Vec<u32>) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !node.mounted_in_layout {
            out.push(id);
        }
        for &c in &node.children {
            self.collect_unmounted_preorder(c, out);
        }
    }

    fn flush_and_commit_layout(&mut self) -> Result<Vec<u32>, String> {
        let mut deltas: Vec<LayoutDelta> = Vec::new();
        let res = {
            let mut emit = |d: LayoutDelta| {
                deltas.push(d);
                Ok(())
            };
            let fut = self.layout.flush(&self.text_source, &mut emit);
            block_on_noop(fut)
        };
        let stats = match res {
            Ok(stats) => stats,
            Err(err) => {
                while self.layout.rollback().is_none() {}
                return Err(format!("layout flush failed: {err:?}"));
            }
        };
        while !self.layout.commit() {}
        self.last_layout_stats = stats;
        self.last_layout_deltas = deltas.len();
        let mut delta_ids = Vec::with_capacity(deltas.len());
        for d in deltas {
            if let Some(node) = self.nodes.get_mut(&d.id.slot) {
                node.rect = d.rect;
                delta_ids.push(d.id.slot);
            }
        }
        Ok(delta_ids)
    }

    fn publish_scene_incremental(
        &mut self,
        structure_dirty: bool,
        dirty_nodes: &[u32],
    ) -> Result<bool, String> {
        if !structure_dirty {
            if let Some(mut tables) = self.cached_tables.take() {
                for &id in dirty_nodes {
                    if let (Some(&idx), Some(node)) =
                        (self.cached_item_idx.get(&id), self.nodes.get(&id))
                    {
                        if let Some(item) = tables.items.get_mut(idx) {
                            let kind = node.scene_kind();
                            let flags = node.scene_flags();
                            let x = node.rect.x as f32 / 64.0;
                            let y = node.rect.y as f32 / 64.0;
                            let w = (node.rect.width as f32 / 64.0).max(0.0);
                            let h = (node.rect.height as f32 / 64.0).max(0.0);
                            item.node =
                                Node::new(id, node.generation, kind as u32, flags, x, y, w, h);
                            sync_node_sides(node, kind, w, h, &mut tables.sides);
                        }
                    }
                }
                let offer_tables = tables.clone();
                self.cached_tables = Some(tables);
                self.producer.offer(offer_tables)?;
                return Ok(self.producer.snapshot().header.revision > 0);
            }
        }
        let mut items = Vec::with_capacity(self.nodes.len());
        let mut sides = Sides::default();
        self.cached_item_idx.clear();
        let roots = self.roots.clone();
        for &root_id in &roots {
            self.collect_scene_preorder(root_id, &mut items, &mut sides);
        }
        for (idx, item) in items.iter().enumerate() {
            self.cached_item_idx.insert(item.node.node, idx);
        }
        let tables = Tables {
            roots,
            items,
            sides,
        };
        let offer_tables = tables.clone();
        self.cached_tables = Some(tables);
        self.producer.offer(offer_tables)?;
        Ok(self.producer.snapshot().header.revision > 0)
    }

    fn collect_scene_preorder(&self, id: u32, items: &mut Vec<Item>, sides: &mut Sides) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if matches!(node.computed.display, exact_core::style_ir::Display::None) {
            return;
        }
        let kind = node.scene_kind();
        let flags = node.scene_flags();
        let x = node.rect.x as f32 / 64.0;
        let y = node.rect.y as f32 / 64.0;
        let w = (node.rect.width as f32 / 64.0).max(0.0);
        let h = (node.rect.height as f32 / 64.0).max(0.0);

        let visible_children: Vec<u32> = node
            .children
            .iter()
            .copied()
            .filter(|cid| {
                self.nodes.get(cid).is_some_and(|c| {
                    !matches!(c.computed.display, exact_core::style_ir::Display::None)
                })
            })
            .collect();

        items.push(Item {
            node: Node::new(id, node.generation, kind as u32, flags, x, y, w, h),
            children: visible_children.clone(),
        });

        sync_node_sides(node, kind, w, h, sides);

        for &c in &visible_children {
            self.collect_scene_preorder(c, items, sides);
        }
    }
}

fn sync_node_sides(node: &HostNode, kind: Kind, w: f32, h: f32, sides: &mut Sides) {
    let id = node.id;
    let key = u64::from(id);

    // Text / Field text row (only when non-empty layout frame)
    if let Some(t) = &node.text {
        if w > 0.0 && h > 0.0 {
            sides.texts.insert(key, (Text::new(id), t.clone()));
        } else {
            sides.texts.remove(&key);
        }
    } else if kind == Kind::Field {
        let display_text = node
            .meta
            .value
            .as_deref()
            .filter(|v| !v.is_empty())
            .or(node.meta.placeholder.as_deref())
            .unwrap_or("");
        if !display_text.is_empty() {
            sides
                .texts
                .insert(key, (Text::new(id), display_text.to_string()));
        } else {
            sides.texts.remove(&key);
        }
    } else {
        sides.texts.remove(&key);
    }

    // Accessibility label
    if let Some(label) = node.meta.label.as_ref().or(node.meta.placeholder.as_ref()) {
        sides.labels.insert(key, (Label::new(id), label.clone()));
    } else {
        sides.labels.remove(&key);
    }

    // Heading side table + authored Role::Heading
    if node.tag == "heading" {
        let level = node.meta.level.unwrap_or(1).clamp(1, 6);
        let size = node
            .paint
            .font_size
            .unwrap_or_else(|| node.computed.font_size as f32 / 64.0);
        let weight = u32::from(node.paint.font_weight.unwrap_or(700));
        sides
            .headings
            .insert(key, (Heading::new(id, level, size, weight), String::new()));
        sides.roles.insert(
            key,
            (Authored::new(id, Role::Heading as u32, 0, 0), String::new()),
        );
    } else {
        sides.headings.remove(&key);
        if let Some(role_name) = &node.meta.role {
            if let Some(role) = Role::named(role_name) {
                sides
                    .roles
                    .insert(key, (Authored::new(id, role as u32, 0, 0), String::new()));
            } else {
                sides.roles.remove(&key);
            }
        } else {
            sides.roles.remove(&key);
        }
    }

    // Font size
    if let Some(size) = node.paint.font_size {
        sides
            .fonts
            .insert(key, (Font::new(id, size), String::new()));
    } else {
        sides.fonts.remove(&key);
    }

    // Text colour
    if let Some(rgba) = node.paint.text_color {
        sides
            .colours
            .insert(key, (TextColour::new(id, rgba, rgba), String::new()));
    } else {
        sides.colours.remove(&key);
    }

    // Box paint (background, border, radius)
    let bg = node.paint.background.unwrap_or(0);
    let bw = node.paint.border_width;
    let bc = node.paint.border_color.unwrap_or(0);
    let br = node.paint.border_radius;
    if (bg & 0xff) != 0 || bw > 0.0 || br > 0.0 {
        let paint = Paint::new(
            id, bg, bg, bw, bc, bc, bw, bc, bc, bw, bc, bc, bw, bc, bc, br, br, br, br, br, br, br,
            br,
        );
        sides.paints.insert(key, (paint, String::new()));
    } else {
        sides.paints.remove(&key);
    }
}

fn poll_bool<E>(mut f: impl FnMut() -> Result<bool, E>) -> Result<(), E> {
    while !f()? {}
    Ok(())
}

fn block_on_noop<T>(mut fut: Pin<Box<dyn Future<Output = T> + '_>>) -> T {
    fn clone(_: *const ()) -> RawWaker {
        noop_raw_waker()
    }
    fn noop(_: *const ()) {}
    fn noop_raw_waker() -> RawWaker {
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    // SAFETY: noop vtable does not dereference the null data pointer.
    let waker = unsafe { Waker::from_raw(noop_raw_waker()) };
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::DimInput;
    use exact_engine_api::DEFAULT_VIEWPORT;

    fn fixed_height_style(h: f32) -> StyleInput {
        StyleInput {
            height: Some(DimInput::Number(h)),
            width: Some(DimInput::Number(100.0)),
            ..StyleInput::default()
        }
    }

    #[test]
    fn keyed_reorder_plus_insert_in_single_commit_matches_arena_layout_order() {
        let mut tree = SceneTree::new(1, DEFAULT_VIEWPORT).expect("tree");
        let root_style = StyleInput {
            display: Some("flex".to_string()),
            flex_direction: Some("column".to_string()),
            width: Some(DimInput::Number(390.0)),
            ..StyleInput::default()
        };
        // Initial children: [X(2, h=20), Y(3, h=40)]
        tree.apply_batch(vec![
            HostOp::Create {
                id: 1,
                tag: "box".to_string(),
                style: Some(root_style),
                meta: None,
                text: None,
            },
            HostOp::Create {
                id: 2,
                tag: "box".to_string(),
                style: Some(fixed_height_style(20.0)),
                meta: None,
                text: None,
            },
            HostOp::Create {
                id: 3,
                tag: "box".to_string(),
                style: Some(fixed_height_style(40.0)),
                meta: None,
                text: None,
            },
            HostOp::Append {
                parent: 1,
                child: 2,
            },
            HostOp::Append {
                parent: 1,
                child: 3,
            },
            HostOp::SetRoot { id: 1 },
        ])
        .expect("initial mount");
        let _ = tree.take_revision();

        // Single commit transforms [X(2), Y(3)] -> [Y(3), N(4, h=30), X(2)]
        tree.apply_batch(vec![
            HostOp::Create {
                id: 4,
                tag: "box".to_string(),
                style: Some(fixed_height_style(30.0)),
                meta: None,
                text: None,
            },
            HostOp::Append {
                parent: 1,
                child: 4,
            },
            HostOp::Append {
                parent: 1,
                child: 2,
            },
        ])
        .expect("reorder + insert commit");

        let y_of = |id: u32| tree.nodes[&id].rect.y as f32 / 64.0;
        assert_eq!(tree.nodes[&1].children, vec![3, 4, 2]);
        assert_eq!(y_of(3), 0.0, "Y(3) must be first at y=0");
        assert_eq!(y_of(4), 40.0, "N(4) must follow Y(3, h=40) at y=40");
        assert_eq!(y_of(2), 70.0, "X(2) must follow N(4, h=30) at y=70");
    }
}
