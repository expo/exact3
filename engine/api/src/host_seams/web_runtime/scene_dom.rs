//! `SceneDom` implementation and deterministic layout helper for [`WebDom`]
//! (LLP 1210.000 D1).
use super::dom::{WebDom, WebOp};
use exact_scene::dom::{
    default_paint_order_own, default_paint_order_reusing, ChildListWatch, DomCommit, HostCover,
    SceneDom, SceneInvocation, SceneNode,
};
use exact_scene::text::{Paragraph, TextMetrics, TextRun, TextStyle};
use exact_scene_schema::dom::{AxisOffer, Frame, NodeKey, Offer, PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::bars::{self, HeaderShape};
use exact_style_api::css::paint_order::{Own, Placed, Potentials};
use exact_style_api::css::{ColorValue, Dimension, Env, StyleProps};
use exact_style_api::{
    AlignItems, AlignSelf, Appearance, BoxSizing, Display, FlexDirection, PositionType, StyleId,
    StyleMask,
};
use std::cell::Cell;
use std::rc::Rc;

/// Structured DOM mutation matching `exact_kernel::Op` for decoupled scene/focus tests.
#[derive(Debug, Clone)]
pub enum DomOp {
    CreateView {
        id: ViewId,
        node_type: NodeType,
    },
    DestroyView {
        id: ViewId,
    },
    SetProp {
        id: ViewId,
        prop: PropId,
        value: PropValue,
    },
    ClearProp {
        id: ViewId,
        prop: PropId,
    },
    SetStyle {
        id: ViewId,
        patch: Box<StyleProps>,
    },
    ClearStyle {
        id: ViewId,
        mask: StyleMask,
        written: bool,
    },
    SetChildren {
        id: ViewId,
        children: Vec<ViewId>,
    },
    AttachRoot {
        id: ViewId,
    },
    DetachRoot {
        id: ViewId,
    },
    SetLooks {
        id: ViewId,
        looks: Vec<(u8, StyleProps)>,
    },
}

impl DomOp {
    fn into_web(self) -> WebOp {
        match self {
            DomOp::CreateView { id, node_type } => WebOp::CreateView { id, node_type },
            DomOp::DestroyView { id } => WebOp::DestroyView { id },
            DomOp::SetProp { id, prop, value } => WebOp::SetProp { id, prop, value },
            DomOp::ClearProp { id, prop } => WebOp::ClearProp { id, prop },
            DomOp::SetStyle { id, patch } => WebOp::SetStyle { id, patch },
            DomOp::ClearStyle { id, mask, .. } => WebOp::ClearStyle { id, mask },
            DomOp::SetChildren { id, children } => WebOp::SetChildren {
                parent: id,
                children,
            },
            DomOp::AttachRoot { id } => WebOp::AttachRoot { id },
            DomOp::DetachRoot { id } => WebOp::DetachRoot { id },
            DomOp::SetLooks { id, looks } => WebOp::SetLooks { id, looks },
        }
    }
}

impl WebDom {
    /// Apply a batch of [`DomOp`]s atomically and return the resulting [`DomCommit`].
    pub fn commit(&mut self, ops: &[DomOp]) -> Result<DomCommit, String> {
        let mut live: std::collections::HashSet<ViewId> = self.by_id.keys().copied().collect();
        for op in ops {
            match op {
                DomOp::CreateView { id, .. } => {
                    live.insert(*id);
                }
                DomOp::DestroyView { id } => {
                    if !live.remove(id) {
                        return Err(format!("unknown view {id}"));
                    }
                }
                DomOp::AttachRoot { id } => {
                    if !live.contains(id) {
                        return Err(format!("unknown root {id}"));
                    }
                }
                DomOp::SetChildren { id, children } => {
                    if !live.contains(id)
                        || children.contains(id)
                        || children.iter().any(|c| !live.contains(c))
                    {
                        return Err(format!("invalid SetChildren for {id}"));
                    }
                }
                _ => {}
            }
        }
        let web_ops: Vec<WebOp> = ops.iter().cloned().map(DomOp::into_web).collect();
        let receipt = self.commit_web_ops(&web_ops)?;
        if receipt.layout_invalidated {
            self.layout_offers.clear();
        }
        Ok(receipt)
    }

    /// Whether `root` needs layout under `offer`.
    pub fn needs_layout(&self, root: ViewId, offer: Offer) -> Result<bool, String> {
        if !self.by_id.contains_key(&root) {
            return Err(format!("unknown root {root}"));
        }
        Ok(self.layout_offers.get(&root) != Some(&offer))
    }

    /// Fingerprint of retained DOM + layout state (read-only).
    pub fn retained_fingerprint(&self) -> (u64, u64, u64, usize) {
        (
            self.incarnation,
            self.epoch,
            self.publication_serial,
            self.by_id.len(),
        )
    }

    /// Key for wire id `id`.
    pub fn key_of(&self, id: ViewId) -> Option<NodeKey> {
        self.node(id).map(|n| n.key)
    }

    /// Slot index for wire id `id`.
    pub fn slot_of(&self, id: ViewId) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// Root slot indices.
    pub fn root_slots(&self) -> Vec<u32> {
        self.roots
            .iter()
            .filter_map(|id| self.by_id.get(id).copied())
            .collect()
    }

    /// All live slot indices.
    pub fn live_slots(&self) -> Vec<u32> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.as_ref().map(|_| i as u32))
            .collect()
    }

    /// Wire id of `slot`.
    pub fn slot_id(&self, slot: u32) -> u32 {
        self.slots[slot as usize].as_ref().map_or(0, |n| n.id)
    }

    /// Key of `slot`.
    pub fn slot_key(&self, slot: u32) -> NodeKey {
        self.slots[slot as usize].as_ref().map_or(
            NodeKey {
                index: slot,
                generation: self.generations[slot as usize],
            },
            |n| n.key,
        )
    }

    /// Whether `slot` is a root.
    pub fn slot_is_root(&self, slot: u32) -> bool {
        self.slots[slot as usize]
            .as_ref()
            .is_some_and(|n| n.is_root)
    }

    /// Parent slot index of `slot`.
    pub fn slot_parent(&self, slot: u32) -> Option<u32> {
        let pid = self.slots[slot as usize].as_ref()?.parent?;
        self.by_id.get(&pid).copied()
    }

    /// Child slot indices of `slot`.
    pub fn slot_children(&self, slot: u32) -> Vec<u32> {
        let Some(node) = self.slots[slot as usize].as_ref() else {
            return Vec::new();
        };
        node.children
            .iter()
            .filter_map(|cid| self.by_id.get(cid).copied())
            .collect()
    }

    /// Props at `slot`.
    pub fn slot_props(&self, slot: u32) -> &PropList {
        static EMPTY: std::sync::OnceLock<PropList> = std::sync::OnceLock::new();
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map_or_else(|| EMPTY.get_or_init(PropList::new), |n| &n.props)
    }

    /// Host cover at `slot`.
    pub fn slot_cover(&self, slot: u32) -> Option<HostCover> {
        self.slots.get(slot as usize)?.as_ref()?.cover
    }

    /// Whether `slot` is an inline run.
    pub fn slot_is_inline_run(&self, slot: u32) -> bool {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .is_some_and(|n| self.is_inline_run(n.id))
    }

    /// NodeType at `slot`.
    pub fn slot_node_type(&self, slot: u32) -> NodeType {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map_or(NodeType::View, |n| n.node_type)
    }

    /// Child-list clock handle for `slot`.
    pub fn slot_child_list_clock(&self, slot: u32) -> Rc<Cell<u64>> {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map(|n| Rc::clone(&n.child_list_clock))
            .unwrap_or_else(|| Rc::new(Cell::new(0)))
    }

    /// Owner token address for child-list watches.
    pub fn owner_token_addr(&self) -> usize {
        Rc::as_ptr(&self.owner_token) as usize
    }

    /// Retained receipts since `epoch`.
    pub fn dom_receipts_since(&self, epoch: u64) -> Option<Vec<DomCommit>> {
        SceneDom::receipts_since(self, epoch)
    }

    /// Retained layout keys since `serial`.
    pub fn dom_layouts_since(&self, serial: u64) -> Option<Vec<NodeKey>> {
        SceneDom::layouts_since(self, serial)
    }

    /// Retained replacement pairs since `since`.
    pub fn dom_replaced_since(&self, since: u64) -> Vec<(u64, Vec<(NodeKey, NodeKey)>)> {
        SceneDom::replaced_since(self, since)
    }

    /// Last measured text metrics for `id`.
    pub fn text_measurement_of(&self, id: ViewId) -> Option<TextMetrics> {
        SceneDom::text_measurement(self, id)
    }

    /// Apply a batch of [`DomOp`]s and record row replacement pairs at the new epoch.
    pub fn commit_replacing(
        &mut self,
        ops: &[DomOp],
        pairs: &[(NodeKey, NodeKey)],
    ) -> Result<DomCommit, String> {
        let commit = self.commit(ops)?;
        self.record_replaced(pairs.to_vec());
        Ok(commit)
    }
}

#[derive(Debug)]
struct WebChildListWatch {
    owner: usize,
    clock: Rc<Cell<u64>>,
    seen: u64,
}

impl ChildListWatch for WebChildListWatch {
    fn owner_token(&self) -> usize {
        self.owner
    }

    fn changed(&mut self) -> bool {
        let now = self.clock.get();
        let prev = std::mem::replace(&mut self.seen, now);
        prev != now
    }
}

impl WebDom {
    /// Current incarnation counter (incremented on [`Self::rehydrate`]).
    pub fn incarnation(&self) -> u64 {
        self.incarnation
    }

    /// Current commit epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Current layout publication serial.
    pub fn publication_serial(&self) -> u64 {
        self.publication_serial
    }

    /// Simulate rehydration: clone the live tree into a new allocation namespace (fresh `owner_token`),
    /// bumping `incarnation` while keeping retained epoch/receipts.
    pub fn rehydrated(&self) -> Self {
        let mut copy = self.clone();
        copy.incarnation += 1;
        copy.owner_token = Rc::new(());
        for slot in &mut copy.slots {
            if let Some(node) = slot.as_mut() {
                node.child_list_clock = Rc::new(Cell::new(0));
            }
        }
        copy
    }

    /// Clear all nodes and reset the DOM into a fresh incarnation.
    pub fn reset(&mut self) {
        let next_incarnation = self.incarnation + 1;
        *self = Self::default();
        self.incarnation = next_incarnation;
    }

    /// Simulate rehydration in place: bump incarnation and clear retained receipt/layout history.
    pub fn rehydrate(&mut self) {
        self.incarnation += 1;
        self.receipts.clear();
        self.layouts.clear();
        self.replaced.clear();
        self.owner_token = Rc::new(());
    }

    /// Record row replacement pairs at the current epoch (for list row-pair tests).
    pub fn record_replaced(&mut self, pairs: Vec<(NodeKey, NodeKey)>) {
        if !pairs.is_empty() {
            self.replaced.push((self.epoch, pairs));
        }
    }

    /// Set or clear a host cover on `id`.
    pub fn set_host_cover(&mut self, id: ViewId, cover: Option<HostCover>) {
        if let Some(n) = self.node_mut(id) {
            n.cover = cover;
        }
    }

    /// Set a node's frame directly, recording a layout change if it moved/resized.
    pub fn set_frame(&mut self, id: ViewId, frame: Frame) {
        if let Some(n) = self.node_mut(id) {
            if n.frame != frame {
                n.frame = frame;
                let key = n.key;
                self.publication_serial += 1;
                self.layouts.push((self.publication_serial, vec![key]));
            }
        }
    }

    /// Deterministic box/flex/text layout pass for scene and focus tests.
    pub fn compute_layout(&mut self, root: ViewId, offer: Offer) -> Result<(), String> {
        let offer_w = match offer.width {
            AxisOffer::Definite(w) => w.max(0.0),
            _ => 390.0,
        };
        let offer_h = match offer.height {
            AxisOffer::Definite(h) => h.max(0.0),
            _ => 844.0,
        };
        let mut updates: Vec<(ViewId, Frame, Option<TextMetrics>)> = Vec::new();
        self.layout_subtree(root, 0.0, 0.0, offer_w, offer_h, None, None, &mut updates);
        let old_rel: Vec<(ViewId, (f32, f32))> = updates
            .iter()
            .filter_map(|&(id, _, _)| {
                let n = self.node(id)?;
                let (px, py) = n
                    .parent
                    .and_then(|p| self.node(p))
                    .map_or((0.0, 0.0), |p| (p.frame.x, p.frame.y));
                Some((id, (n.frame.x - px, n.frame.y - py)))
            })
            .collect();
        let mut changed = Vec::new();
        let mut changed_ids = std::collections::HashSet::new();
        for &(id, frame, metrics) in &updates {
            if let Some(n) = self.node_mut(id) {
                if n.frame != frame || n.text_measurement != metrics {
                    n.frame = frame;
                    n.text_measurement = metrics;
                    changed.push(n.key);
                    changed_ids.insert(id);
                }
            }
        }
        for (id, prev_rel) in old_rel {
            if changed_ids.contains(&id) {
                continue;
            }
            if let Some(n) = self.node(id) {
                let (px, py) = n
                    .parent
                    .and_then(|p| self.node(p))
                    .map_or((0.0, 0.0), |p| (p.frame.x, p.frame.y));
                let cur_rel = (n.frame.x - px, n.frame.y - py);
                if cur_rel != prev_rel {
                    changed.push(n.key);
                }
            }
        }
        if !changed.is_empty() {
            self.publication_serial += 1;
            const MAX_LAYOUTS: usize = 64;
            if self.layouts.len() >= MAX_LAYOUTS {
                self.layouts.remove(0);
            }
            self.layouts.push((self.publication_serial, changed));
        }
        self.layout_offers.insert(root, offer);
        Ok(())
    }

    fn resolve_dim(dim: &Dimension, env: &Env, basis: f32) -> Option<f32> {
        match dim.resolve(env) {
            Dimension::Points(v) if v.is_finite() => Some(v.max(0.0)),
            Dimension::Percent(p) if p.is_finite() => Some((basis * p / 100.0).max(0.0)),
            _ => None,
        }
    }

    fn resolve_signed_dim(dim: &Dimension, env: &Env, basis: f32) -> Option<f32> {
        match dim.resolve(env) {
            Dimension::Points(v) if v.is_finite() => Some(v),
            Dimension::Percent(p) if p.is_finite() => Some(basis * p / 100.0),
            _ => None,
        }
    }

    fn zero_descendants(
        &self,
        id: ViewId,
        x: f32,
        y: f32,
        out: &mut Vec<(ViewId, Frame, Option<TextMetrics>)>,
    ) {
        let Some(n) = self.node(id) else {
            return;
        };
        for &cid in n.child_ids() {
            out.push((
                cid,
                Frame {
                    x,
                    y,
                    width: 0.0,
                    height: 0.0,
                },
                None,
            ));
            self.zero_descendants(cid, x, y, out);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_subtree(
        &self,
        id: ViewId,
        x: f32,
        y: f32,
        avail_w: f32,
        avail_h: f32,
        forced_w: Option<f32>,
        forced_h: Option<f32>,
        out: &mut Vec<(ViewId, Frame, Option<TextMetrics>)>,
    ) -> (f32, f32) {
        let Some(n) = self.node(id) else {
            return (0.0, 0.0);
        };
        let s = n.style;
        if s.display == Display::None || n.node_type.is_metadata() {
            out.push((id, Frame::default(), None));
            return (0.0, 0.0);
        }
        let env = &self.env;
        let pad_l = Self::resolve_dim(&s.padding_left, env, avail_w).unwrap_or(0.0);
        let pad_r = Self::resolve_dim(&s.padding_right, env, avail_w).unwrap_or(0.0);
        let pad_t = Self::resolve_dim(&s.padding_top, env, avail_h).unwrap_or(0.0);
        let pad_b = Self::resolve_dim(&s.padding_bottom, env, avail_h).unwrap_or(0.0);
        let [bt, br, bb, bl] = s.border_widths_in(env);
        let inset_x = pad_l + pad_r + bl + br;
        let inset_y = pad_t + pad_b + bt + bb;

        let to_border_w = |v: f32| match s.box_sizing {
            BoxSizing::BorderBox => v,
            BoxSizing::ContentBox => v + inset_x,
        };
        let to_border_h = |v: f32| match s.box_sizing {
            BoxSizing::BorderBox => v,
            BoxSizing::ContentBox => v + inset_y,
        };
        let authored_w = Self::resolve_dim(&s.width, env, avail_w).map(to_border_w);
        let authored_h = Self::resolve_dim(&s.height, env, avail_h).map(to_border_h);
        let target_w = authored_w.or(forced_w);
        let target_h = authored_h.or(forced_h);

        let is_native_control =
            n.node_type == NodeType::Control && s.appearance != Appearance::None;
        let mut text_metrics = None;
        let (content_w, content_h) = if is_native_control {
            self.zero_descendants(id, x, y, out);
            let ts = self.text_style(id);
            let runs = self.text_runs(id);
            let chars: usize = runs.iter().map(|r| r.text.chars().count()).sum();
            let cw = (chars as f32) * ts.font_size * 0.6;
            (cw, 34.0)
        } else if n.node_type == NodeType::Text || n.node_type == NodeType::TextInput {
            let ts = self.text_style(id);
            let runs = self.text_runs(id);
            let chars: usize = runs.iter().map(|r| r.text.chars().count()).sum();
            let cw = (chars as f32) * ts.font_size * 0.6;
            let lh = ts.line_height.unwrap_or(ts.font_size * 1.2);
            let inner_avail_w = target_w
                .map(|w| (w - inset_x).max(0.0))
                .unwrap_or(avail_w.max(0.0));
            let box_w = target_w
                .map(|w| (w - inset_x).max(0.0))
                .unwrap_or_else(|| cw.min(inner_avail_w));
            let lines = if box_w > 0.0 && cw > box_w {
                (cw / box_w).ceil().max(1.0)
            } else {
                1.0
            };
            let h = target_h
                .map(|h| (h - inset_y).max(0.0))
                .unwrap_or(lines * lh);
            text_metrics = Some(TextMetrics {
                width: box_w,
                height: h,
                first_baseline: Some(ts.font_size * 0.8),
                pending: false,
            });
            (box_w, h)
        } else {
            let inner_w = (target_w.unwrap_or(avail_w) - inset_x).max(0.0);
            let inner_h = (target_h.unwrap_or(avail_h) - inset_y).max(0.0);
            let horizontal = s.display == Display::Flex
                && matches!(
                    s.flex_direction,
                    FlexDirection::Row | FlexDirection::RowReverse
                );
            let gap_x = s.column_gap.max(0.0);
            let gap_y = s.row_gap.max(0.0);
            let mut cx = x + pad_l + bl;
            let mut cy = y + pad_t + bt;
            let mut max_w = 0.0f32;
            let mut max_h = 0.0f32;
            let mut flow_count = 0usize;
            for &cid in n.child_ids() {
                let Some(cn) = self.node(cid) else { continue };
                if cn.style.position_type == PositionType::Absolute {
                    let abs_w = (target_w.unwrap_or(avail_w) - bl - br).max(0.0);
                    let abs_h = (target_h.unwrap_or(avail_h) - bt - bb).max(0.0);
                    let l = Self::resolve_signed_dim(&cn.style.left, env, abs_w);
                    let r = Self::resolve_signed_dim(&cn.style.right, env, abs_w);
                    let t = Self::resolve_signed_dim(&cn.style.top, env, abs_h);
                    let b = Self::resolve_signed_dim(&cn.style.bottom, env, abs_h);
                    let ax = x + bl + l.unwrap_or(0.0);
                    let ay = y + bt + t.unwrap_or(0.0);
                    let child_fw = match (l, r) {
                        (Some(lv), Some(rv)) => Some((abs_w - lv - rv).max(0.0)),
                        _ => None,
                    };
                    let child_fh = match (t, b) {
                        (Some(tv), Some(bv)) => Some((abs_h - tv - bv).max(0.0)),
                        _ => None,
                    };
                    self.layout_subtree(cid, ax, ay, abs_w, abs_h, child_fw, child_fh, out);
                    continue;
                }
                if flow_count > 0 {
                    if horizontal {
                        cx += gap_x;
                    } else {
                        cy += gap_y;
                    }
                }
                let ml =
                    Self::resolve_signed_dim(&cn.style.margin_left, env, inner_w).unwrap_or(0.0);
                let mr =
                    Self::resolve_signed_dim(&cn.style.margin_right, env, inner_w).unwrap_or(0.0);
                let mt =
                    Self::resolve_signed_dim(&cn.style.margin_top, env, inner_h).unwrap_or(0.0);
                let mb =
                    Self::resolve_signed_dim(&cn.style.margin_bottom, env, inner_h).unwrap_or(0.0);
                let stretch_cross = cn.style.align_self == AlignSelf::Stretch
                    || (cn.style.align_self == AlignSelf::Auto
                        && matches!(s.align_items, AlignItems::Stretch | AlignItems::Normal));
                let child_fw = if !horizontal && stretch_cross && target_w.is_some() {
                    Some((inner_w - ml - mr).max(0.0))
                } else {
                    None
                };
                let (cw, ch) = self.layout_subtree(
                    cid,
                    cx + ml,
                    cy + mt,
                    (inner_w - ml - mr).max(0.0),
                    inner_h,
                    child_fw,
                    None,
                    out,
                );
                if horizontal {
                    cx += ml + cw + mr;
                    max_w = (cx - (x + pad_l + bl)).max(max_w);
                    max_h = max_h.max(mt + ch + mb);
                } else {
                    cy += mt + ch + mb;
                    max_w = max_w.max(ml + cw + mr);
                    max_h = (cy - (y + pad_t + bt)).max(max_h);
                }
                flow_count += 1;
            }
            (max_w, max_h)
        };

        let w = target_w.unwrap_or_else(|| {
            if n.is_root {
                avail_w
            } else {
                (content_w + inset_x).min(avail_w.max(content_w + inset_x))
            }
        });
        let h = target_h.unwrap_or(content_h + inset_y);
        out.push((
            id,
            Frame {
                x,
                y,
                width: w,
                height: h,
            },
            text_metrics,
        ));
        (w, h)
    }

    /// Whether any live node currently sets `prop`.
    pub fn has_prop(&self, prop: PropId) -> bool {
        self.slots.iter().flatten().any(|n| n.props.contains(prop))
    }

    /// All live nodes whose `id` prop equals `name`, in preorder.
    pub fn find_by_id(&self, name: &str) -> Vec<NodeKey> {
        let mut out = Vec::new();
        let mut stack: Vec<ViewId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.node(id) else { continue };
            if n.props.str(PropId::Id) == Some(name) {
                out.push(n.key);
            }
            for &child in n.child_ids().iter().rev() {
                stack.push(child);
            }
        }
        out
    }

    /// Whether `id` is a navigation route under an ancestor naming a `navigationBack` outlet.
    pub fn is_route(&self, id: ViewId) -> bool {
        let Some(node) = self.node(id) else {
            return false;
        };
        if !node.props.contains(PropId::NavigationKey) {
            return false;
        }
        let mut at = node.parent;
        while let Some(parent) = at.and_then(|p| self.node(p)) {
            if parent.props.contains(PropId::NavigationBack) {
                return true;
            }
            at = parent.parent;
        }
        false
    }

    fn inherited_walk(
        &self,
        id: ViewId,
        rows: StyleMask,
        visit: &mut dyn FnMut(&StyleProps, StyleMask),
    ) {
        let control_rows = StyleMask::of(StyleId::TextColor)
            .union(StyleMask::of(StyleId::FontSize))
            .union(StyleMask::of(StyleId::FontWeight))
            .union(StyleMask::of(StyleId::TextAlign));
        let mut remaining = rows;
        let mut at = self.node(id);
        if let Some(first) = at {
            remaining = remaining.minus(first.style.mask);
            let is_control = first.node_type == NodeType::Control
                || (first.node_type == NodeType::TextInput
                    && first.style.appearance != exact_style_api::Appearance::None);
            if is_control {
                remaining = remaining.minus(control_rows.minus(first.style.written));
            }
            at = first.parent.and_then(|p| self.node(p));
        }
        while let Some(node) = at {
            if remaining.is_empty() {
                break;
            }
            let take = node.style.mask.intersect(remaining);
            if !take.is_empty() {
                visit(node.style, take);
                remaining = remaining.minus(take);
            }
            let is_control = node.node_type == NodeType::Control
                || (node.node_type == NodeType::TextInput
                    && node.style.appearance != exact_style_api::Appearance::None);
            if is_control {
                remaining = remaining.minus(control_rows.minus(node.style.written));
            }
            at = node.parent.and_then(|p| self.node(p));
        }
    }

    /// Inherited text color for `id`.
    pub fn text_color(&self, id: ViewId) -> ColorValue {
        let mut at = self.node(id);
        while let Some(n) = at {
            if n.style.mask.has(StyleId::TextColor) {
                return n.style.text_color;
            }
            at = n.parent.and_then(|p| self.node(p));
        }
        StyleProps::default().text_color
    }

    /// Resolved text style for `id`.
    pub fn text_style(&self, id: ViewId) -> TextStyle {
        let Some(n) = self.node(id) else {
            let mut ts = TextStyle::from_style(&StyleProps::default());
            ts.font_size = self.env.root_font_size;
            return ts;
        };
        let mut rows = StyleMask::EMPTY;
        for row in TextStyle::ROWS {
            rows.set(row);
        }
        let mut tr = exact_scene::text::TextRows::of(n.style);
        let mut saw_font_size = n.style.mask.has(StyleId::FontSize);
        self.inherited_walk(id, rows, &mut |from, mask| {
            if mask.has(StyleId::FontSize) {
                saw_font_size = true;
            }
            tr.take(from, mask);
        });
        let mut ts = tr.style();
        if !saw_font_size {
            ts.font_size = self.env.root_font_size;
        }
        ts
    }

    /// Resolved paragraph style for `id`.
    pub fn paragraph(&self, id: ViewId) -> Paragraph {
        let Some(n) = self.node(id) else {
            return Paragraph::from_style(&StyleProps::default());
        };
        Paragraph::from_rows(n.style, |rows, visit| self.inherited_walk(id, rows, visit))
    }

    /// Flattened text runs for `id`.
    pub fn text_runs(&self, id: ViewId) -> Vec<TextRun<'_>> {
        let mut out = Vec::new();
        self.collect_runs(id, &mut out);
        out
    }

    fn collect_runs<'a>(&'a self, id: ViewId, out: &mut Vec<TextRun<'a>>) {
        let Some(n) = self.node(id) else { return };
        if let Some(t) = n.props.str(PropId::Text) {
            out.push(TextRun::new(t, self.text_style(id)));
            return;
        }
        for &cid in n.child_ids() {
            if self
                .node(cid)
                .is_some_and(|c| c.node_type == NodeType::Text)
            {
                self.collect_runs(cid, out);
            }
        }
    }
}

impl SceneDom for WebDom {
    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn epoch(&self) -> u64 {
        self.epoch
    }

    fn publication_serial(&self) -> u64 {
        self.publication_serial
    }

    fn roots(&self) -> Vec<u32> {
        self.roots.clone()
    }

    fn root_slots(&self) -> Vec<u32> {
        self.roots
            .iter()
            .filter_map(|id| self.by_id.get(id).copied())
            .collect()
    }

    fn live_slots(&self) -> Vec<u32> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.as_ref().map(|_| i as u32))
            .collect()
    }

    fn node(&self, id: u32) -> Option<SceneNode<'_>> {
        let n = WebDom::node(self, id)?;
        Some(SceneNode::new(
            self,
            n.id,
            n.key,
            n.node_type,
            n.parent,
            n.props,
            n.style,
            n.frame,
            n.is_root,
        ))
    }

    fn node_by_key(&self, key: NodeKey) -> Option<SceneNode<'_>> {
        let n = WebDom::node_by_key(self, key)?;
        Some(SceneNode::new(
            self,
            n.id,
            n.key,
            n.node_type,
            n.parent,
            n.props,
            n.style,
            n.frame,
            n.is_root,
        ))
    }

    fn key_of(&self, id: u32) -> Option<NodeKey> {
        WebDom::node(self, id).map(|n| n.key)
    }

    fn slot_of(&self, id: u32) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    fn slot_id(&self, slot: u32) -> u32 {
        self.slots[slot as usize].as_ref().map_or(0, |n| n.id)
    }

    fn slot_key(&self, slot: u32) -> NodeKey {
        self.slots[slot as usize].as_ref().map_or(
            NodeKey {
                index: slot,
                generation: self.generations[slot as usize],
            },
            |n| n.key,
        )
    }

    fn slot_is_root(&self, slot: u32) -> bool {
        self.slots[slot as usize]
            .as_ref()
            .is_some_and(|n| n.is_root)
    }

    fn slot_parent(&self, slot: u32) -> Option<u32> {
        let pid = self.slots[slot as usize].as_ref()?.parent?;
        self.by_id.get(&pid).copied()
    }

    fn slot_children(&self, slot: u32) -> Vec<u32> {
        let Some(node) = self.slots[slot as usize].as_ref() else {
            return Vec::new();
        };
        node.children
            .iter()
            .filter_map(|cid| self.by_id.get(cid).copied())
            .collect()
    }

    fn slot_props(&self, slot: u32) -> &PropList {
        static EMPTY: std::sync::OnceLock<PropList> = std::sync::OnceLock::new();
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map_or_else(|| EMPTY.get_or_init(PropList::new), |n| &n.props)
    }

    fn slot_cover(&self, slot: u32) -> Option<HostCover> {
        self.slots.get(slot as usize)?.as_ref()?.cover
    }

    fn slot_is_inline_run(&self, slot: u32) -> bool {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .is_some_and(|n| self.is_inline_run(n.id))
    }

    fn slot_node_type(&self, slot: u32) -> NodeType {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map_or(NodeType::View, |n| n.node_type)
    }

    fn children_of(&self, id: u32) -> Vec<u32> {
        WebDom::node(self, id).map_or_else(Vec::new, |n| n.children())
    }

    fn env(&self) -> Env {
        self.env.clone()
    }

    fn env_of(&self, id: u32) -> Env {
        WebDom::env_of(self, id)
    }

    fn has_prop(&self, prop: PropId) -> bool {
        WebDom::has_prop(self, prop)
    }

    fn find_by_id(&self, name: &str) -> Vec<NodeKey> {
        WebDom::find_by_id(self, name)
    }

    fn receipts_since(&self, epoch: u64) -> Option<Vec<DomCommit>> {
        if epoch == self.epoch {
            return Some(Vec::new());
        }
        if epoch > self.epoch {
            return None;
        }
        let first = self.receipts.first()?.epoch;
        if epoch + 1 < first {
            return None;
        }
        Some(
            self.receipts
                .iter()
                .filter(|r| r.epoch > epoch)
                .cloned()
                .collect(),
        )
    }

    fn layouts_since(&self, serial: u64) -> Option<Vec<NodeKey>> {
        if serial == self.publication_serial {
            return Some(Vec::new());
        }
        if serial > self.publication_serial {
            return None;
        }
        let first = self.layouts.first()?.0;
        if serial + 1 < first {
            return None;
        }
        let mut out = Vec::new();
        for (s, keys) in &self.layouts {
            if *s > serial {
                out.extend_from_slice(keys);
            }
        }
        Some(out)
    }

    fn replaced_since(&self, since: u64) -> Vec<(u64, Vec<(NodeKey, NodeKey)>)> {
        self.replaced
            .iter()
            .filter(|(e, _)| *e > since)
            .cloned()
            .collect()
    }

    fn block_roots(&self) -> Vec<NodeKey> {
        Vec::new()
    }

    fn paint_order(&self) -> Vec<(u32, Placed)> {
        WebDom::paint_order(self)
    }

    fn paint_order_own(&self, id: u32) -> Option<Own> {
        default_paint_order_own(self, id)
    }

    fn paint_order_reusing(
        &self,
        known: &mut dyn FnMut(u32) -> Option<Potentials>,
    ) -> Vec<(u32, Placed, Potentials)> {
        default_paint_order_reusing(self, known)
    }

    fn text_color(&self, id: u32) -> ColorValue {
        WebDom::text_color(self, id)
    }

    fn text_style(&self, id: u32) -> TextStyle {
        WebDom::text_style(self, id)
    }

    fn text_runs(&self, id: u32) -> Vec<TextRun<'_>> {
        WebDom::text_runs(self, id)
    }

    fn paragraph(&self, id: u32) -> Paragraph {
        WebDom::paragraph(self, id)
    }

    fn text_measurement(&self, id: u32) -> Option<TextMetrics> {
        let &slot = self.by_id.get(&id)?;
        self.slots.get(slot as usize)?.as_ref()?.text_measurement
    }

    fn is_inline_run(&self, id: u32) -> bool {
        WebDom::node(self, id).is_some_and(|n| n.is_inline_run())
    }

    fn symbol_color_said(&self, id: u32) -> bool {
        WebDom::node(self, id).is_some_and(|n| n.symbol_color_said())
    }

    fn has_looks(&self, id: u32) -> bool {
        WebDom::node(self, id).is_some_and(|n| n.has_looks())
    }

    fn is_route(&self, id: u32) -> bool {
        WebDom::is_route(self, id)
    }

    fn route_bar(&self, id: u32, pressed: &dyn Fn(u32) -> bool) -> Option<HeaderShape<u32>> {
        if !WebDom::is_route(self, id) {
            return None;
        }
        struct Live<'a> {
            dom: &'a WebDom,
            pressed: &'a dyn Fn(u32) -> bool,
        }
        impl bars::Tree for Live<'_> {
            type Node = u32;
            fn facts(&self, nid: u32) -> u32 {
                let Some(node) = SceneDom::node(self.dom, nid) else {
                    return 0;
                };
                let opens = SceneInvocation::of(self.dom, &node).is_some_and(|i| i.opens());
                node.bar_facts((self.pressed)(nid), opens, None)
            }
            fn children(&self, nid: u32) -> Vec<u32> {
                self.dom.children_of(nid)
            }
        }
        bars::header_bar(&Live { dom: self, pressed }, id, true)
    }

    fn bar_text(&self, id: u32) -> Option<String> {
        WebDom::bar_text(self, id)
    }

    fn watch_child_list(&self, slot: u32) -> Box<dyn ChildListWatch> {
        let clock = self
            .slots
            .get(slot as usize)
            .and_then(|s| s.as_ref())
            .map(|n| Rc::clone(&n.child_list_clock))
            .unwrap_or_else(|| Rc::new(Cell::new(0)));
        let seen = clock.get();
        Box::new(WebChildListWatch {
            owner: Rc::as_ptr(&self.owner_token) as usize,
            clock,
            seen,
        })
    }

    fn child_list_owner_token(&self) -> usize {
        Rc::as_ptr(&self.owner_token) as usize
    }
}
