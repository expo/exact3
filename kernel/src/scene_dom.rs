//! Minimal `SceneDom` implementation for legacy `Kernel` until Phase 3 deletion (LLP 1210.000 D1).
use crate::arena::ChildListRevision as KernelChildListRevision;
use crate::{Kernel, NodeKey, NodeType, PropId, PropList};
use exact_scene::dom::{ChildListWatch, DomCommit, FocusMembers, HostCover, SceneDom, SceneNode};
use exact_scene::text::{Paragraph, TextMetrics, TextRun, TextStyle};
use exact_style_api::css::bars::HeaderShape;
use exact_style_api::css::paint_order::{Own, Placed, Potentials};
use exact_style_api::css::{ColorValue, Env};

#[derive(Debug)]
struct KernelChildListWatch(KernelChildListRevision);

impl ChildListWatch for KernelChildListWatch {
    fn owner_token(&self) -> usize {
        self.0.owner_token()
    }

    fn changed(&mut self) -> bool {
        self.0.changed()
    }
}

impl SceneDom for Kernel {
    fn incarnation(&self) -> u64 {
        Kernel::incarnation(self)
    }

    fn epoch(&self) -> u64 {
        Kernel::epoch(self)
    }

    fn publication_serial(&self) -> u64 {
        Kernel::publication_serial(self)
    }

    fn roots(&self) -> Vec<u32> {
        Kernel::roots(self)
    }

    fn root_slots(&self) -> Vec<u32> {
        self.arena().roots().to_vec()
    }

    fn live_slots(&self) -> Vec<u32> {
        self.arena().iter_live().collect()
    }

    fn node(&self, id: u32) -> Option<SceneNode<'_>> {
        let n = Kernel::node(self, id)?;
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
        let n = Kernel::node_by_key(self, key)?;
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
        self.arena().key_of(id)
    }

    fn slot_of(&self, id: u32) -> Option<u32> {
        self.arena().slot_of(id)
    }

    fn slot_id(&self, slot: u32) -> u32 {
        self.arena().local_id(slot)
    }

    fn slot_key(&self, slot: u32) -> NodeKey {
        self.arena().key(slot)
    }

    fn slot_is_root(&self, slot: u32) -> bool {
        self.arena().is_root(slot)
    }

    fn slot_parent(&self, slot: u32) -> Option<u32> {
        self.arena().parent(slot)
    }

    fn slot_children(&self, slot: u32) -> Vec<u32> {
        self.arena().children(slot).to_vec()
    }

    fn slot_props(&self, slot: u32) -> &PropList {
        self.arena().props(slot)
    }

    fn slot_cover(&self, slot: u32) -> Option<HostCover> {
        self.arena().cover(slot)
    }

    fn slot_is_inline_run(&self, slot: u32) -> bool {
        self.arena().is_inline_run(slot)
    }

    fn slot_node_type(&self, slot: u32) -> NodeType {
        self.arena().node_type(slot)
    }

    fn children_of(&self, id: u32) -> Vec<u32> {
        Kernel::node(self, id).map_or_else(Vec::new, |n| n.children())
    }

    fn env(&self) -> Env {
        self.arena().env().clone()
    }

    fn env_of(&self, id: u32) -> Env {
        Kernel::env_of(self, id)
    }

    fn has_prop(&self, prop: PropId) -> bool {
        Kernel::has_prop(self, prop)
    }

    fn find_by_id(&self, name: &str) -> Vec<NodeKey> {
        Kernel::find_by_id(self, name)
    }

    fn receipts_since(&self, epoch: u64) -> Option<Vec<DomCommit>> {
        let iter = Kernel::receipts_since(self, epoch)?;
        Some(
            iter.map(|r| DomCommit {
                epoch: r.epoch,
                created: r.created,
                destroyed: r.destroyed,
                touched: r.touched,
                renewed: r.renewed,
                display_changed: r.display_changed,
                layout_invalidated: r.layout_invalidated,
            })
            .collect(),
        )
    }

    fn layouts_since(&self, serial: u64) -> Option<Vec<NodeKey>> {
        Kernel::layouts_since(self, serial).map(|it| it.collect())
    }

    fn replaced_since(&self, since: u64) -> Vec<(u64, Vec<(NodeKey, NodeKey)>)> {
        Kernel::replaced_since(self, since)
            .map(|(epoch, pairs)| (epoch, pairs.to_vec()))
            .collect()
    }

    fn block_roots(&self) -> Vec<NodeKey> {
        Kernel::block_roots(self).collect()
    }

    fn paint_order(&self) -> Vec<(u32, Placed)> {
        Kernel::paint_order(self)
    }

    fn paint_order_own(&self, id: u32) -> Option<Own> {
        let slot = self.arena().slot_of(id)?;
        Some(crate::paint_order::own(self.arena(), slot))
    }

    fn paint_order_reusing(
        &self,
        known: &mut dyn FnMut(u32) -> Option<Potentials>,
    ) -> Vec<(u32, Placed, Potentials)> {
        Kernel::paint_order_reusing(self, known)
    }

    fn text_color(&self, id: u32) -> ColorValue {
        Kernel::node(self, id)
            .map(|n| n.text_color())
            .unwrap_or_default()
    }

    fn text_style(&self, id: u32) -> TextStyle {
        Kernel::node(self, id)
            .map(|n| n.text_style())
            .unwrap_or_else(|| TextStyle::from_style(&crate::StyleProps::default()))
    }

    fn text_runs(&self, id: u32) -> Vec<TextRun<'_>> {
        Kernel::node(self, id)
            .map(|n| n.text_runs())
            .unwrap_or_default()
    }

    fn paragraph(&self, id: u32) -> Paragraph {
        Kernel::node(self, id)
            .map(|n| n.paragraph())
            .unwrap_or_else(|| Paragraph::from_style(&crate::StyleProps::default()))
    }

    fn text_measurement(&self, id: u32) -> Option<TextMetrics> {
        Kernel::text_measurement(self, id)
    }

    fn is_inline_run(&self, id: u32) -> bool {
        Kernel::node(self, id).is_some_and(|n| n.is_inline_run())
    }

    fn symbol_color_said(&self, id: u32) -> bool {
        Kernel::node(self, id).is_some_and(|n| n.symbol_color_said())
    }

    fn has_looks(&self, id: u32) -> bool {
        self.arena()
            .slot_of(id)
            .is_some_and(|slot| !self.arena().looks(slot).is_empty())
    }

    fn is_route(&self, id: u32) -> bool {
        Kernel::is_route(self, id)
    }

    fn route_bar(&self, id: u32, pressed: &dyn Fn(u32) -> bool) -> Option<HeaderShape<u32>> {
        Kernel::route_bar(self, id, pressed)
    }

    fn bar_text(&self, id: u32) -> Option<String> {
        Kernel::bar_text(self, id)
    }

    fn watch_child_list(&self, slot: u32) -> Box<dyn ChildListWatch> {
        Box::new(KernelChildListWatch(self.arena().watch_child_list(slot)))
    }

    fn child_list_owner_token(&self) -> usize {
        KernelChildListRevision::arena_owner_token(self.arena())
    }

    fn role_focus_owner(&self, view: u32) -> Option<u32> {
        Kernel::role_focus_owner(self, view)
    }

    fn role_focus_fallback(&self, view: u32) -> Option<u32> {
        Kernel::role_focus_fallback(self, view)
    }

    fn role_focus_members(&self, owner: u32, visit: &mut dyn FnMut()) -> Option<FocusMembers> {
        Kernel::role_focus_members(self, owner, visit)
    }

    fn radio_group_from(&self, first: u32, candidates: &mut dyn Iterator<Item = u32>) -> Vec<u32> {
        Kernel::radio_group_from(self, first, candidates)
    }

    fn radio_focus_members(&self, members: Vec<u32>) -> Option<FocusMembers> {
        Kernel::radio_focus_members(self, members)
    }
}
