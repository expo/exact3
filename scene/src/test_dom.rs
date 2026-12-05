//! Bridges `exact_engine_api::host_seams::web_runtime::WebDom` into `crate::dom::SceneDom`
//! for `exact-scene` unit tests (`cargo test -p exact-scene --lib`), where `crate` and the
//! library `exact_scene` linked by `exact-engine-api` are distinct Cargo crate instances.
use crate::dom::{
    default_paint_order_own, default_paint_order_reusing, ChildListWatch, DomCommit, HostCover,
    SceneDom, SceneInvocation, SceneNode,
};
use crate::text::{Paragraph, TextMetrics, TextRun, TextStyle};
use exact_engine_api::host_seams::web_runtime::{DomOp, WebDom};
use exact_scene_schema::dom::{NodeKey, PropList};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::bars::{self, HeaderShape};
use exact_style_api::css::paint_order::{Own, Placed, Potentials};
use exact_style_api::css::{ColorValue, Env};
use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

#[derive(Debug)]
struct Watch {
    owner: usize,
    clock: Rc<Cell<u64>>,
    seen: u64,
}

impl ChildListWatch for Watch {
    fn owner_token(&self) -> usize {
        self.owner
    }
    fn changed(&mut self) -> bool {
        let now = self.clock.get();
        let prev = std::mem::replace(&mut self.seen, now);
        prev != now
    }
}

pub(crate) struct TestDom(pub WebDom);

impl TestDom {
    pub fn with_monospace() -> Self {
        Self(WebDom::with_monospace())
    }

    pub fn rehydrated(&self) -> Self {
        Self(self.0.rehydrated())
    }

    pub fn commit(&mut self, ops: &[DomOp]) -> Result<DomCommit, String> {
        let r = self.0.commit(ops)?;
        Ok(DomCommit {
            epoch: r.epoch,
            created: r.created,
            destroyed: r.destroyed,
            touched: r.touched,
            renewed: r.renewed,
            display_changed: r.display_changed,
            layout_invalidated: r.layout_invalidated,
        })
    }
}

impl Deref for TestDom {
    type Target = WebDom;
    fn deref(&self) -> &WebDom {
        &self.0
    }
}

impl DerefMut for TestDom {
    fn deref_mut(&mut self) -> &mut WebDom {
        &mut self.0
    }
}

pub(crate) struct TestDomRef<'a>(pub &'a WebDom);

impl<'a> Deref for TestDomRef<'a> {
    type Target = WebDom;
    fn deref(&self) -> &WebDom {
        self.0
    }
}

macro_rules! impl_scene_dom {
    ($ty:ty) => {
        impl SceneDom for $ty {
            fn incarnation(&self) -> u64 {
                self.0.incarnation()
            }
            fn epoch(&self) -> u64 {
                self.0.epoch()
            }
            fn publication_serial(&self) -> u64 {
                self.0.publication_serial()
            }
            fn roots(&self) -> Vec<u32> {
                self.0.roots()
            }
            fn root_slots(&self) -> Vec<u32> {
                self.0.root_slots()
            }
            fn live_slots(&self) -> Vec<u32> {
                self.0.live_slots()
            }
            fn node(&self, id: u32) -> Option<SceneNode<'_>> {
                let n = self.0.node(id)?;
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
                let n = self.0.node_by_key(key)?;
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
                self.0.key_of(id)
            }
            fn slot_of(&self, id: u32) -> Option<u32> {
                self.0.slot_of(id)
            }
            fn slot_id(&self, slot: u32) -> u32 {
                self.0.slot_id(slot)
            }
            fn slot_key(&self, slot: u32) -> NodeKey {
                self.0.slot_key(slot)
            }
            fn slot_is_root(&self, slot: u32) -> bool {
                self.0.slot_is_root(slot)
            }
            fn slot_parent(&self, slot: u32) -> Option<u32> {
                self.0.slot_parent(slot)
            }
            fn slot_children(&self, slot: u32) -> Vec<u32> {
                self.0.slot_children(slot)
            }
            fn slot_props(&self, slot: u32) -> &PropList {
                self.0.slot_props(slot)
            }
            fn slot_cover(&self, slot: u32) -> Option<HostCover> {
                self.0.slot_cover(slot).map(|c| match format!("{c:?}").as_str() {
                    "Whole" => HostCover::Whole,
                    _ => HostCover::Edges([0.; 4]),
                })
            }
            fn slot_is_inline_run(&self, slot: u32) -> bool {
                self.0.slot_is_inline_run(slot)
            }
            fn slot_node_type(&self, slot: u32) -> NodeType {
                self.0.slot_node_type(slot)
            }
            fn children_of(&self, id: u32) -> Vec<u32> {
                self.0.node(id).map_or_else(Vec::new, |n| n.children())
            }
            fn env(&self) -> Env {
                self.0.env().clone()
            }
            fn env_of(&self, id: u32) -> Env {
                self.0.env_of(id)
            }
            fn has_prop(&self, prop: PropId) -> bool {
                self.0.has_prop(prop)
            }
            fn find_by_id(&self, name: &str) -> Vec<NodeKey> {
                self.0.find_by_id(name)
            }
            fn receipts_since(&self, epoch: u64) -> Option<Vec<DomCommit>> {
                self.0.dom_receipts_since(epoch).map(|list| {
                    list.into_iter()
                        .map(|r| DomCommit {
                            epoch: r.epoch,
                            created: r.created,
                            destroyed: r.destroyed,
                            touched: r.touched,
                            renewed: r.renewed,
                            display_changed: r.display_changed,
                            layout_invalidated: r.layout_invalidated,
                        })
                        .collect()
                })
            }
            fn layouts_since(&self, serial: u64) -> Option<Vec<NodeKey>> {
                self.0.dom_layouts_since(serial)
            }
            fn replaced_since(&self, since: u64) -> Vec<(u64, Vec<(NodeKey, NodeKey)>)> {
                self.0.dom_replaced_since(since)
            }
            fn block_roots(&self) -> Vec<NodeKey> {
                Vec::new()
            }
            fn paint_order(&self) -> Vec<(u32, Placed)> {
                self.0.paint_order()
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
                self.0.text_color(id)
            }
            fn text_style(&self, id: u32) -> TextStyle {
                self.0.text_style(id)
            }
            fn text_runs(&self, id: u32) -> Vec<TextRun<'_>> {
                self.0.text_runs(id).into_iter().map(|r| TextRun::new(r.text, r.style)).collect()
            }
            fn paragraph(&self, id: u32) -> Paragraph {
                let p = self.0.paragraph(id);
                Paragraph {
                    markup: crate::text::Markup::from_prop(
                        self.0.node(id).and_then(|n| n.props.str(PropId::Markup)),
                    ),
                    strut: p.strut,
                    direction: p.direction,
                    text_align: p.text_align,
                    line_clamp: p.line_clamp,
                    text_overflow: p.text_overflow,
                    overflow_wrap: p.overflow_wrap,
                    white_space: p.white_space,
                    text_wrap_style: p.text_wrap_style,
                    text_indent: p.text_indent,
                    hyphens: p.hyphens,
                    text_box_trim: p.text_box_trim,
                    text_box_edge: p.text_box_edge,
                }
            }
            fn text_measurement(&self, id: u32) -> Option<TextMetrics> {
                self.0.text_measurement_of(id).map(|m| TextMetrics {
                    width: m.width,
                    height: m.height,
                    first_baseline: m.first_baseline,
                    pending: m.pending,
                })
            }
            fn is_inline_run(&self, id: u32) -> bool {
                self.0.node(id).is_some_and(|n| n.is_inline_run())
            }
            fn symbol_color_said(&self, id: u32) -> bool {
                self.0.node(id).is_some_and(|n| n.symbol_color_said())
            }
            fn has_looks(&self, id: u32) -> bool {
                self.0.node(id).is_some_and(|n| n.has_looks())
            }
            fn is_route(&self, id: u32) -> bool {
                self.0.is_route(id)
            }
            fn route_bar(
                &self,
                id: u32,
                pressed: &dyn Fn(u32) -> bool,
            ) -> Option<HeaderShape<u32>> {
                if !self.0.is_route(id) {
                    return None;
                }
                struct Live<'a> {
                    dom: &'a dyn SceneDom,
                    pressed: &'a dyn Fn(u32) -> bool,
                }
                impl bars::Tree for Live<'_> {
                    type Node = u32;
                    fn facts(&self, nid: u32) -> u32 {
                        let Some(node) = self.dom.node(nid) else {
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
                self.0.bar_text(id)
            }
            fn watch_child_list(&self, slot: u32) -> Box<dyn ChildListWatch> {
                let clock = self.0.slot_child_list_clock(slot);
                let seen = clock.get();
                Box::new(Watch { owner: self.0.owner_token_addr(), clock, seen })
            }
            fn child_list_owner_token(&self) -> usize {
                self.0.owner_token_addr()
            }
        }
    };
}

impl_scene_dom!(TestDom);
impl_scene_dom!(TestDomRef<'_>);
