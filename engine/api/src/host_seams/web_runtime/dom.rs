//! Layout-free DOM node arena for web projection and evaluation (LLP 1210.004 D4).

use crate::host_seams::head::{head_of, inactive_of, Head, HeadNode};
use exact_scene::dom::{DomCommit, HostCover};
use exact_scene::text::TextMetrics;
use exact_scene_schema::dom::{Frame, IdMap, NodeKey, PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::bars;
use exact_style_api::css::paint_order::{self, Child, Own, Placed, Potentials};
use exact_style_api::css::{Env, NodeFacts, StyleProps};
use exact_style_api::{Display, StyleId, StyleMask, Visibility};
use std::cell::Cell;
use std::rc::Rc;

/// Mutation operation applied to a [`WebDom`].
#[derive(Debug, Clone)]
pub enum WebOp {
    /// Create a node with wire id and type.
    CreateView {
        /// Wire id.
        id: ViewId,
        /// Node type.
        node_type: NodeType,
    },
    /// Destroy a node.
    DestroyView {
        /// Wire id.
        id: ViewId,
    },
    /// Set a single prop.
    SetProp {
        /// Wire id.
        id: ViewId,
        /// Prop id.
        prop: PropId,
        /// Prop value.
        value: PropValue,
    },
    /// Clear a single prop.
    ClearProp {
        /// Wire id.
        id: ViewId,
        /// Prop id.
        prop: PropId,
    },
    /// Merge a style patch onto a node.
    SetStyle {
        /// Wire id.
        id: ViewId,
        /// Patch.
        patch: Box<StyleProps>,
    },
    /// Clear style rows listed in `mask`.
    ClearStyle {
        /// Wire id.
        id: ViewId,
        /// Cleared rows.
        mask: StyleMask,
    },
    /// Set state looks (`(state_bits, patch)`).
    SetLooks {
        /// Wire id.
        id: ViewId,
        /// Looks list.
        looks: Vec<(u8, StyleProps)>,
    },
    /// Replace a parent's child list.
    SetChildren {
        /// Parent wire id.
        parent: ViewId,
        /// New child ids.
        children: Vec<ViewId>,
    },
    /// Attach a root node.
    AttachRoot {
        /// Root wire id.
        id: ViewId,
    },
    /// Detach a root node.
    DetachRoot {
        /// Root wire id.
        id: ViewId,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct WebNode {
    pub(crate) id: ViewId,
    pub(crate) key: NodeKey,
    pub(crate) node_type: NodeType,
    pub(crate) parent: Option<ViewId>,
    pub(crate) children: Vec<ViewId>,
    pub(crate) props: PropList,
    pub(crate) style: StyleProps,
    pub(crate) looks: Vec<(u8, StyleProps)>,
    pub(crate) is_root: bool,
    pub(crate) frame: Frame,
    pub(crate) cover: Option<HostCover>,
    pub(crate) child_list_clock: Rc<Cell<u64>>,
    pub(crate) text_measurement: Option<TextMetrics>,
}

/// Borrowed view of a live node inside [`WebDom`].
#[derive(Clone, Copy)]
pub struct WebNodeRef<'a> {
    dom: &'a WebDom,
    node: &'a WebNode,
    /// Wire id.
    pub id: ViewId,
    /// Arena key.
    pub key: NodeKey,
    /// Node type.
    pub node_type: NodeType,
    /// Parent wire id, if attached.
    pub parent: Option<ViewId>,
    /// Props.
    pub props: &'a PropList,
    /// Style rows.
    pub style: &'a StyleProps,
    /// Computed frame box.
    pub frame: Frame,
    /// Whether this node is a root.
    pub is_root: bool,
}

impl<'a> WebNodeRef<'a> {
    /// Direct child wire ids in order.
    pub fn child_ids(&self) -> &'a [ViewId] {
        &self.node.children
    }

    /// Owned copy of direct child wire ids in order.
    pub fn children(&self) -> Vec<ViewId> {
        self.node.children.clone()
    }

    /// Nearest ancestor (or self) that explicitly sets `row`.
    pub fn style_given(&self, row: StyleId) -> Option<&'a StyleProps> {
        let mut at = Some(*self);
        while let Some(node) = at {
            if node.style.mask.has(row) {
                return Some(node.style);
            }
            at = node.parent.and_then(|p| self.dom.node(p));
        }
        None
    }

    /// Direct child nodes in order.
    pub fn child_nodes(&self) -> impl Iterator<Item = WebNodeRef<'a>> + 'a {
        let dom = self.dom;
        self.node
            .children
            .iter()
            .filter_map(move |&id| dom.node(id))
    }

    /// State looks on this node.
    pub fn looks(&self) -> &'a [(u8, StyleProps)] {
        &self.node.looks
    }

    /// Whether this node has any state looks.
    pub fn has_looks(&self) -> bool {
        !self.node.looks.is_empty()
    }

    /// Whether this is a `Text` inside a `Text` (inline run of a paragraph).
    pub fn is_inline_run(&self) -> bool {
        self.node_type == NodeType::Text
            && self
                .parent
                .and_then(|p| self.dom.node(p))
                .is_some_and(|p| p.node_type == NodeType::Text)
    }

    /// Whether the author explicitly wrote `row` on this node.
    pub fn says(&self, row: StyleId) -> bool {
        self.style.written.has(row)
    }

    /// Inherited style row lookup: nearest ancestor setting `row`, else default.
    pub fn computed_row<T>(&self, row: StyleId, get: impl Fn(&StyleProps) -> T) -> T {
        let mut at = Some(*self);
        while let Some(node) = at {
            if node.style.mask.has(row) {
                return get(node.style);
            }
            at = node.parent.and_then(|p| self.dom.node(p));
        }
        get(&StyleProps::default())
    }

    /// Computed [`RowValue`] for `row` (walking ancestors if inherited).
    pub fn computed(&self, row: StyleId) -> exact_style_api::css::RowValue<'a> {
        static DEFAULT: std::sync::OnceLock<StyleProps> = std::sync::OnceLock::new();
        if row.inherited() {
            let mut at = Some(*self);
            while let Some(node) = at {
                if node.style.mask.has(row) {
                    return node.style.get(row);
                }
                at = node.parent.and_then(|p| self.dom.node(p));
            }
            return DEFAULT.get_or_init(StyleProps::default).get(row);
        }
        if self.style.mask.has(row) {
            self.style.get(row)
        } else {
            DEFAULT.get_or_init(StyleProps::default).get(row)
        }
    }

    /// Nearest ancestor (or self) setting inherited style row `row`.
    pub fn source_of(&self, row: StyleId) -> Option<ViewId> {
        let mut at = Some(*self);
        while let Some(node) = at {
            if node.style.mask.has(row) {
                return Some(node.id);
            }
            at = node.parent.and_then(|p| self.dom.node(p));
        }
        None
    }

    /// Node whose platform text style supplies inherited row `row`, if any.
    pub fn style_source_of(&self, row: StyleId) -> Option<ViewId> {
        if !matches!(row, StyleId::FontWeight | StyleId::LineHeight) {
            return None;
        }
        let mut at = Some(*self);
        while let Some(node) = at {
            if node.style.mask.has(row) {
                return None;
            }
            if node.props.bool(PropId::FontShorthand) == Some(true)
                && node.style.mask.has(StyleId::FontSize)
            {
                return Some(node.id);
            }
            at = node.parent.and_then(|p| self.dom.node(p));
        }
        None
    }

    /// Whether `row` is implied by a heading's platform defaults rather than authored.
    pub fn heading_implies(&self, row: StyleId) -> bool {
        matches!(row, StyleId::FontSize | StyleId::FontWeight)
            && self.style.mask.has(row)
            && !self.style.written.has(row)
            && self.props.str(PropId::AccessibilityRole) == Some("heading")
    }

    /// Whether this is a symbol image whose `color` was authored on it or an ancestor
    /// (LLP 1121 stage 9 B, D10).
    pub fn symbol_color_said(&self) -> bool {
        if self.node_type != NodeType::Image
            || !self
                .props
                .str(PropId::ImageSource)
                .is_some_and(|s| s.starts_with("symbol:"))
        {
            return false;
        }
        let mut at = Some(*self);
        while let Some(node) = at {
            if node.node_type == NodeType::Control {
                return false;
            }
            if node.style.mask.has(StyleId::TextColor) {
                return node.style.written.has(StyleId::TextColor);
            }
            at = node.parent.and_then(|p| self.dom.node(p));
        }
        false
    }

    /// Node facts record used by document and bar projections.
    pub fn facts(&self) -> NodeFacts<'a> {
        NodeFacts {
            id: self.id,
            node_type: self.node_type,
            style: self.style,
            props: self.props,
            has_looks: !self.node.looks.is_empty(),
            is_root: self.is_root,
            inline_run: self.is_inline_run(),
            symbol_color: self.symbol_color_said(),
        }
    }

    /// Bar facts bits (including inherited visibility).
    pub fn bar_facts(&self, press: bool, opens: bool, back: Option<&str>) -> u32 {
        let unseen =
            self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible;
        bars::fact::of(&self.facts(), press, opens, back)
            | if unseen { bars::fact::HIDDEN } else { 0 }
    }
}

/// A selectable `<option>` inside a `<select>` control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The option's node id.
    pub view: ViewId,
    /// Its `value`, or its text content with HTML whitespace collapsed.
    pub value: String,
    /// Its display text, with HTML whitespace collapsed.
    pub label: String,
    /// Whether it may not be chosen.
    pub disabled: bool,
}

/// Layout-free DOM node arena shared by web projection and [`super::WebRunner`].
#[derive(Debug, Clone)]
pub struct WebDom {
    pub(crate) slots: Vec<Option<WebNode>>,
    pub(crate) generations: Vec<u32>,
    pub(crate) by_id: IdMap<ViewId, u32>,
    pub(crate) id_generations: IdMap<ViewId, u32>,
    pub(crate) roots: Vec<ViewId>,
    pub(crate) env: Env,
    pub(crate) incarnation: u64,
    pub(crate) epoch: u64,
    pub(crate) publication_serial: u64,
    pub(crate) receipts: Vec<DomCommit>,
    pub(crate) layouts: Vec<(u64, Vec<NodeKey>)>,
    pub(crate) replaced: Vec<(u64, Vec<(NodeKey, NodeKey)>)>,
    pub(crate) owner_token: Rc<()>,
    pub(crate) layout_offers: IdMap<ViewId, exact_scene_schema::dom::Offer>,
}

impl Default for WebDom {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            generations: Vec::new(),
            by_id: IdMap::default(),
            id_generations: IdMap::default(),
            roots: Vec::new(),
            env: Env::default(),
            incarnation: 1,
            epoch: 0,
            publication_serial: 0,
            receipts: Vec::new(),
            layouts: Vec::new(),
            replaced: Vec::new(),
            owner_token: Rc::new(()),
            layout_offers: IdMap::default(),
        }
    }
}

impl WebDom {
    /// Create an empty DOM with default environment.
    pub fn new() -> Self {
        Self::default()
    }

    /// Compatibility constructor matching `Kernel::with_monospace()`.
    pub fn with_monospace() -> Self {
        Self::default()
    }

    /// Compatibility constructor matching `Kernel::detached()`.
    pub fn detached() -> Self {
        Self::default()
    }

    /// Apply a batch of DOM operations, recording a commit receipt.
    pub fn apply(&mut self, ops: &[WebOp]) -> Result<(), String> {
        self.commit_web_ops(ops).map(|_| ())
    }

    /// Apply a batch of DOM operations and return the commit receipt.
    pub fn commit_web_ops(&mut self, ops: &[WebOp]) -> Result<DomCommit, String> {
        use std::collections::HashSet;
        let mut created: Vec<NodeKey> = Vec::new();
        let mut created_set: HashSet<NodeKey> = HashSet::new();
        let mut destroyed: Vec<NodeKey> = Vec::new();
        let mut touched: Vec<NodeKey> = Vec::new();
        let mut touched_set: HashSet<NodeKey> = HashSet::new();
        let mut display_changed: Vec<NodeKey> = Vec::new();
        let mut display_set: HashSet<NodeKey> = HashSet::new();
        let mut layout_invalidated = false;

        macro_rules! mark_touched {
            ($key:expr) => {{
                let k = $key;
                if !created_set.contains(&k) && touched_set.insert(k) {
                    touched.push(k);
                }
            }};
        }

        for op in ops {
            match op {
                WebOp::CreateView { id, node_type } => {
                    let key = self.create_view(*id, *node_type);
                    if created_set.insert(key) {
                        created.push(key);
                    }
                    layout_invalidated = true;
                }
                WebOp::DestroyView { id } => {
                    let (removed, parents) = self.destroy_view_collecting(*id);
                    for k in removed {
                        created_set.remove(&k);
                        touched_set.remove(&k);
                        destroyed.push(k);
                    }
                    for pk in parents {
                        mark_touched!(pk);
                    }
                    layout_invalidated = true;
                }
                WebOp::SetProp { id, prop, value } => {
                    if let Some(n) = self.node_mut(*id) {
                        let key = n.key;
                        n.props.set(*prop, value.clone());
                        mark_touched!(key);
                        if matches!(
                            prop,
                            PropId::Text
                                | PropId::Value
                                | PropId::Placeholder
                                | PropId::ImageSource
                                | PropId::NavigationKey
                                | PropId::NavigationBack
                                | PropId::NavigationBar
                                | PropId::NavigationScroll
                        ) {
                            layout_invalidated = true;
                        }
                    }
                }
                WebOp::ClearProp { id, prop } => {
                    if let Some(n) = self.node_mut(*id) {
                        let key = n.key;
                        n.props.remove(*prop);
                        mark_touched!(key);
                        layout_invalidated = true;
                    }
                }
                WebOp::SetStyle { id, patch } => {
                    if let Some(n) = self.node_mut(*id) {
                        let key = n.key;
                        let old_display = n.style.display;
                        let accent_changed = patch.mask.has(StyleId::AccentColor)
                            && n.style.accent_color != patch.accent_color;
                        n.style.apply_patch(patch);
                        if n.style.display != old_display && display_set.insert(key) {
                            display_changed.push(key);
                        }
                        mark_touched!(key);
                        if accent_changed {
                            let mut stack = self.node(*id).map_or_else(Vec::new, |n| n.children());
                            while let Some(cid) = stack.pop() {
                                if let Some(cn) = self.node(cid) {
                                    let stops = cn.style.mask.has(StyleId::AccentColor)
                                        && !matches!(
                                            cn.style.accent_color,
                                            Some(exact_style_api::css::ColorValue::Role(r))
                                                if exact_style_api::css::roles::is_tint_role(r)
                                        );
                                    if !stops {
                                        mark_touched!(cn.key);
                                        stack.extend(cn.children());
                                    }
                                }
                            }
                        }
                        layout_invalidated = true;
                    }
                }
                WebOp::ClearStyle { id, mask } => {
                    if let Some(n) = self.node_mut(*id) {
                        let key = n.key;
                        let old_display = n.style.display;
                        n.style.clear(*mask);
                        if n.style.display != old_display && display_set.insert(key) {
                            display_changed.push(key);
                        }
                        mark_touched!(key);
                        layout_invalidated = true;
                    }
                }
                WebOp::SetLooks { id, looks } => {
                    if let Some(n) = self.node_mut(*id) {
                        let key = n.key;
                        n.looks = looks.clone();
                        mark_touched!(key);
                    }
                }
                WebOp::SetChildren { parent, children } => {
                    let old_parents: Vec<NodeKey> = children
                        .iter()
                        .filter_map(|c| self.node(*c).and_then(|n| n.parent))
                        .filter(|p| p != parent)
                        .filter_map(|p| self.node(p).map(|n| n.key))
                        .collect();
                    self.set_children(*parent, children);
                    if let Some(k) = self.node(*parent).map(|n| n.key) {
                        mark_touched!(k);
                    }
                    for pk in old_parents {
                        mark_touched!(pk);
                    }
                    layout_invalidated = true;
                }
                WebOp::AttachRoot { id } => {
                    self.attach_root(*id);
                    if let Some(k) = self.node(*id).map(|n| n.key) {
                        mark_touched!(k);
                    }
                    layout_invalidated = true;
                }
                WebOp::DetachRoot { id } => {
                    self.detach_root(*id);
                    if let Some(k) = self.node(*id).map(|n| n.key) {
                        mark_touched!(k);
                    }
                    layout_invalidated = true;
                }
            }
        }

        created.retain(|k| created_set.contains(k));
        touched.retain(|k| touched_set.contains(k));
        self.epoch += 1;
        let receipt = DomCommit {
            epoch: self.epoch,
            created,
            destroyed,
            touched,
            renewed: Vec::new(),
            display_changed,
            layout_invalidated,
        };
        const MAX_RECEIPTS: usize = 64;
        if self.receipts.len() >= MAX_RECEIPTS {
            self.receipts.remove(0);
        }
        self.receipts.push(receipt.clone());
        Ok(receipt)
    }

    /// Create or reset a node with wire id `id`.
    pub fn create_view(&mut self, id: ViewId, node_type: NodeType) -> NodeKey {
        let gen = self
            .id_generations
            .get(&id)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1)
            .max(1);
        self.id_generations.insert(id, gen);
        if let Some(&slot) = self.by_id.get(&id) {
            self.generations[slot as usize] = gen;
            let key = NodeKey {
                index: slot,
                generation: gen,
            };
            self.slots[slot as usize] = Some(WebNode {
                id,
                key,
                node_type,
                parent: None,
                children: Vec::new(),
                props: PropList::new(),
                style: StyleProps::default(),
                looks: Vec::new(),
                is_root: false,
                frame: Frame::default(),
                cover: None,
                child_list_clock: Rc::new(Cell::new(0)),
                text_measurement: None,
            });
            return key;
        }
        let slot = self.slots.len() as u32;
        self.generations.push(gen);
        let key = NodeKey {
            index: slot,
            generation: gen,
        };
        self.slots.push(Some(WebNode {
            id,
            key,
            node_type,
            parent: None,
            children: Vec::new(),
            props: PropList::new(),
            style: StyleProps::default(),
            looks: Vec::new(),
            is_root: false,
            frame: Frame::default(),
            cover: None,
            child_list_clock: Rc::new(Cell::new(0)),
            text_measurement: None,
        }));
        self.by_id.insert(id, slot);
        key
    }

    /// Destroy a node and detach it from its parent/roots.
    pub fn destroy_view(&mut self, id: ViewId) {
        let _ = self.destroy_view_collecting(id);
    }

    fn destroy_view_collecting(&mut self, id: ViewId) -> (Vec<NodeKey>, Vec<NodeKey>) {
        let mut destroyed = Vec::new();
        let mut touched_parents = Vec::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            self.roots.retain(|&r| r != cur);
            let Some(slot) = self.by_id.remove(&cur) else {
                continue;
            };
            if let Some(node) = self.slots[slot as usize].take() {
                destroyed.push(node.key);
                if let Some(parent) = node.parent {
                    if let Some(p) = self.node_mut(parent) {
                        p.children.retain(|&c| c != cur);
                        p.child_list_clock.set(p.child_list_clock.get() + 1);
                        touched_parents.push(p.key);
                    }
                }
                for child in node.children {
                    if let Some(c) = self.node_mut(child) {
                        if c.parent == Some(cur) {
                            c.parent = None;
                        }
                    }
                    stack.push(child);
                }
            }
            self.generations[slot as usize] = self.generations[slot as usize].wrapping_add(1);
        }
        (destroyed, touched_parents)
    }

    /// Set a parent's ordered children and update child parent pointers.
    pub fn set_children(&mut self, parent: ViewId, children: &[ViewId]) {
        let old = self
            .node_mut(parent)
            .map(|n| {
                if n.children != children {
                    n.child_list_clock.set(n.child_list_clock.get() + 1);
                }
                std::mem::replace(&mut n.children, children.to_vec())
            })
            .unwrap_or_default();
        for c in old {
            if !children.contains(&c) {
                if let Some(cn) = self.node_mut(c) {
                    if cn.parent == Some(parent) {
                        cn.parent = None;
                    }
                }
            }
        }
        for &c in children {
            let prev_parent = self.node(c).and_then(|n| n.parent);
            if let Some(prev) = prev_parent.filter(|&p| p != parent) {
                if let Some(pn) = self.node_mut(prev) {
                    pn.children.retain(|&x| x != c);
                    pn.child_list_clock.set(pn.child_list_clock.get() + 1);
                }
            }
            if let Some(cn) = self.node_mut(c) {
                cn.parent = Some(parent);
                cn.is_root = false;
            }
            self.roots.retain(|&r| r != c);
        }
    }

    /// Attach a node as a document root.
    pub fn attach_root(&mut self, id: ViewId) {
        if !self.roots.contains(&id) {
            self.roots.push(id);
        }
        if let Some(n) = self.node_mut(id) {
            n.is_root = true;
            n.parent = None;
        }
    }

    /// Detach a root node.
    pub fn detach_root(&mut self, id: ViewId) {
        self.roots.retain(|&r| r != id);
        if let Some(n) = self.node_mut(id) {
            n.is_root = false;
        }
    }

    pub(crate) fn node_mut(&mut self, id: ViewId) -> Option<&mut WebNode> {
        let &slot = self.by_id.get(&id)?;
        self.slots.get_mut(slot as usize)?.as_mut()
    }

    /// Current root wire ids in order.
    pub fn roots(&self) -> Vec<ViewId> {
        self.roots.clone()
    }

    /// Borrow a live node by wire id.
    pub fn node(&self, id: ViewId) -> Option<WebNodeRef<'_>> {
        let &slot = self.by_id.get(&id)?;
        let node = self.slots.get(slot as usize)?.as_ref()?;
        Some(WebNodeRef {
            dom: self,
            node,
            id: node.id,
            key: node.key,
            node_type: node.node_type,
            parent: node.parent,
            props: &node.props,
            style: &node.style,
            frame: node.frame,
            is_root: node.is_root,
        })
    }

    /// Borrow a live node by arena key.
    pub fn node_by_key(&self, key: NodeKey) -> Option<WebNodeRef<'_>> {
        let node = self.slots.get(key.index as usize)?.as_ref()?;
        (node.key.generation == key.generation).then_some(WebNodeRef {
            dom: self,
            node,
            id: node.id,
            key: node.key,
            node_type: node.node_type,
            parent: node.parent,
            props: &node.props,
            style: &node.style,
            frame: node.frame,
            is_root: node.is_root,
        })
    }

    /// All live nodes matching `testId == name`, in preorder across roots.
    pub fn find_by_test_id(&self, name: &str) -> Vec<NodeKey> {
        let mut out = Vec::new();
        let mut stack: Vec<ViewId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.node(id) else { continue };
            if n.props.str(PropId::TestId) == Some(name) {
                out.push(n.key);
            }
            for &child in n.child_ids().iter().rev() {
                stack.push(child);
            }
        }
        out
    }

    /// First live node matching `testId == name` in preorder.
    pub fn find_first_by_test_id(&self, name: &str) -> Option<NodeKey> {
        self.find_by_test_id(name).into_iter().next()
    }

    /// Resolve a target element `id` name in preorder across roots.
    pub fn resolve_id(&self, _from: ViewId, name: &str) -> Option<ViewId> {
        let mut stack: Vec<ViewId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.node(id) else { continue };
            if n.props.str(PropId::Id) == Some(name) {
                return Some(id);
            }
            for &child in n.child_ids().iter().rev() {
                stack.push(child);
            }
        }
        None
    }

    /// Chosen option for a `<select>` control (`value` prop if it matches an option,
    /// else first enabled option).
    pub fn select_chosen(&self, id: ViewId) -> Option<Choice> {
        let node = self.node(id)?;
        let authored = node.props.str(PropId::Value);
        let mut options = Vec::new();
        let mut stack: Vec<ViewId> = node.child_ids().iter().rev().copied().collect();
        while let Some(cid) = stack.pop() {
            let Some(cn) = self.node(cid) else { continue };
            if exact_scene_schema::dom::is_option_node(cn.node_type, cn.props) {
                let disabled = cn.props.bool(PropId::Disabled) == Some(true);
                let mut text = String::new();
                self.collect_text(cid, &mut text);
                let label = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let value = cn
                    .props
                    .str(PropId::Value)
                    .map(str::to_owned)
                    .unwrap_or_else(|| label.clone());
                options.push(Choice {
                    view: cid,
                    value,
                    label,
                    disabled,
                });
            } else {
                for &grand in cn.child_ids().iter().rev() {
                    stack.push(grand);
                }
            }
        }
        match authored {
            Some(v) => options.into_iter().find(|c| c.value == v),
            None => options.into_iter().find(|c| !c.disabled),
        }
    }

    fn collect_text(&self, id: ViewId, out: &mut String) {
        let Some(n) = self.node(id) else { return };
        if let Some(t) = n.props.str(PropId::Text) {
            out.push_str(t);
        }
        for &c in n.child_ids() {
            self.collect_text(c, out);
        }
    }

    /// Global CSS `env(...)` environment.
    pub fn env(&self) -> &Env {
        &self.env
    }

    /// Whether `node` awaits a view timeline (no-op in layout-free web DOM).
    pub fn awaits_view(&self, _node: &WebNodeRef<'_>) -> bool {
        false
    }

    /// Animation row on `node`, or empty list.
    pub fn animation_row(&self, node: &WebNodeRef<'_>) -> exact_motion::Animations {
        (*node.style.animation).clone()
    }

    /// Projected navigation header bar for `route` (LLP 1115.001 D11).
    pub fn route_bar(
        &self,
        route: ViewId,
        pressed: &dyn Fn(ViewId) -> bool,
    ) -> Option<bars::HeaderShape<ViewId>> {
        let route_node = self.node(route)?;
        if route_node.props.str(PropId::NavigationKey).is_none() {
            return None;
        }
        let back = route_node
            .parent
            .and_then(|p| self.node(p))
            .and_then(|p| p.props.str(PropId::NavigationBack))?;
        struct Live<'a> {
            dom: &'a WebDom,
            back: Option<&'a str>,
            pressed: &'a dyn Fn(ViewId) -> bool,
        }
        impl bars::Tree for Live<'_> {
            type Node = ViewId;
            fn facts(&self, id: ViewId) -> u32 {
                let Some(node) = self.dom.node(id) else {
                    return 0;
                };
                let opens = node.props.str(PropId::Popovertarget).is_some()
                    || node.props.str(PropId::Commandfor).is_some();
                node.bar_facts((self.pressed)(id), opens, self.back)
            }
            fn children(&self, id: ViewId) -> Vec<ViewId> {
                self.dom.node(id).map_or(Vec::new(), |n| n.children())
            }
        }
        bars::header_bar(
            &Live {
                dom: self,
                back: Some(back),
                pressed,
            },
            route,
            false,
        )
    }

    /// Preorder text content of a bar item or heading node.
    pub fn bar_text(&self, id: ViewId) -> Option<String> {
        let mut out = String::new();
        self.collect_text(id, &mut out);
        (!out.is_empty()).then_some(out)
    }

    /// Set the CSS `env(...)` environment.
    pub fn set_env(&mut self, env: Env) {
        self.env = env;
    }

    /// Set the root font size (`rem`) in the environment.
    pub fn set_root_font_size(&mut self, px: f32) {
        self.env.root_font_size = px;
    }

    /// Root font size (`rem`).
    pub fn root_font_size(&self) -> f32 {
        self.env.root_font_size
    }

    /// Environment as seen at `id`.
    pub fn env_of(&self, _id: ViewId) -> Env {
        self.env.clone()
    }

    /// Active document head across roots.
    pub fn head(&self) -> Head {
        head_of(self.roots(), |id| self.head_node(id))
    }

    /// Whether `id` lies under an unselected navigation route.
    pub fn inactive(&self, id: ViewId) -> bool {
        inactive_of(
            id,
            |v| self.node(v).and_then(|n| n.parent),
            |v| self.head_node(v),
        )
    }

    fn head_node(&self, id: ViewId) -> Option<HeadNode<'_>> {
        let n = self.node(id)?;
        Some((n.node_type, n.props, n.child_ids()))
    }

    /// Compute per-node paint order (`Placed`) in post-order across roots (LLP 1083.000).
    pub fn paint_order(&self) -> Vec<(ViewId, Placed)> {
        let mut out = Vec::new();
        for &root in &self.roots {
            let own_root = self.paint_own(root, false);
            self.paint_walk(root, &mut out);
            out.push((
                root,
                Placed {
                    isolated: false,
                    rank: paint_order::rank(&own_root, false),
                    policy: own_root.policy,
                },
            ));
        }
        out
    }

    /// Compute paint facts (`Own`) for one node by wire id (LLP 1083.000).
    pub fn paint_own_of(&self, id: ViewId) -> Own {
        let beside = self
            .node(id)
            .and_then(|n| n.parent)
            .and_then(|p| self.node(p))
            .is_some_and(|p| {
                p.child_ids().iter().any(|&c| {
                    self.node(c).is_some_and(|cn| {
                        cn.style.mask.has(StyleId::ShapeOutside)
                            && cn.style.display != Display::None
                    })
                })
            });
        self.paint_own(id, beside)
    }

    fn paint_own(&self, id: ViewId, beside_exclusion: bool) -> Own {
        let Some(node) = self.node(id) else {
            return Own::default();
        };
        let parent_display = node
            .parent
            .and_then(|p| self.node(p))
            .map(|p| p.style.display);
        let holds_layout_transition = node
            .child_nodes()
            .any(|c| c.style.mask.has(StyleId::LayoutTransition));
        paint_order::own_from(paint_order::Facts {
            style: node.style,
            props: node.props,
            kind: node.node_type,
            root: node.is_root,
            parent_display,
            beside_exclusion,
            holds_layout_transition,
        })
    }

    fn paint_walk(&self, id: ViewId, out: &mut Vec<(ViewId, Placed)>) -> Potentials {
        let Some(node) = self.node(id) else {
            return Potentials::default();
        };
        let kids = node.child_ids();
        let beside_exclusion = kids.iter().any(|&c| {
            self.node(c).is_some_and(|cn| {
                cn.style.mask.has(StyleId::ShapeOutside) && cn.style.display != Display::None
            })
        });
        let mut children_data: Vec<(ViewId, Own, Potentials)> = Vec::with_capacity(kids.len());
        for &child in kids {
            let own = self.paint_own(child, beside_exclusion);
            let pot = self.paint_walk(child, out);
            children_data.push((child, own, pot));
        }
        let pairs: Vec<(Own, Potentials)> = children_data.iter().map(|&(_, o, p)| (o, p)).collect();
        let isolated = paint_order::decide(&pairs);
        let mut records = Vec::with_capacity(children_data.len());
        for ((cid, own, pot), iso) in children_data.into_iter().zip(isolated) {
            out.push((
                cid,
                Placed {
                    isolated: iso,
                    rank: paint_order::rank(&own, iso),
                    policy: own.policy,
                },
            ));
            records.push(Child {
                own,
                isolated: iso,
                potentials: pot,
            });
        }
        paint_order::potentials(&records)
    }
}
