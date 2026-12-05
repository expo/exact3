//! Pure DOM read interface for the scene publisher, focus publisher, and live admission
//! (LLP 1210.000 D1).
use crate::text::{Paragraph, TextMetrics, TextRun, TextStyle};
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::{Frame, NodeKey, PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId, RoleAxis, RoleKeys, ROLE_KEYS};
use exact_style_api::css::bars::{self, HeaderShape};
use exact_style_api::css::paint_order::{self as po, Own, Placed, Potentials};
use exact_style_api::css::{ColorValue, Env, NodeFacts, RowValue, StyleProps};
use exact_style_api::{Display, StyleId, Visibility};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// What a button does to its target (`show-popover`, `hide-popover`, `toggle-popover`,
/// `show-modal`, `close`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogAction {
    /// `show-popover`, or `popovertargetaction="show"`.
    Show,
    /// `hide-popover`, or `popovertargetaction="hide"`.
    Hide,
    /// `toggle-popover`, or a `popovertarget` with any other action.
    Toggle,
    /// `show-modal` on a `dialog`.
    ShowModal,
    /// `close` on a `dialog`.
    Close,
}

/// A host container's claim on one box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HostCover {
    /// Points the container's bars cover at the top, right, bottom and left edges.
    Edges([f32; 4]),
    /// Replaced by a native control: the box takes no space.
    Whole,
    /// A scroller inset by these points at its top and bottom edges.
    Inset([f32; 2]),
    /// Space occupied by native scrollers on the right and bottom edges.
    Gutter([f32; 2]),
}

/// Keyboard and entry policy of a focus owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusPolicy {
    /// Axes whose arrows the owner handles.
    pub axis: RoleAxis,
    /// Whether arrows wrap past an end.
    pub wraps: bool,
    /// Whether the owner handles Home and End.
    pub ends: bool,
    /// Whether an accepted arrow also activates its destination.
    pub press: bool,
    /// Whether aria-disabled members remain discoverable by arrows.
    pub discoverable: bool,
    /// Whether the order also handles keys declined by a nearer owner.
    pub fallback: bool,
    /// Whether the platform keeps focus on the owner itself.
    pub container: bool,
}

/// An owner's settled order and sequential preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusMembers {
    /// The owner or the structural radio that carries the order.
    pub owner: ViewId,
    /// Members in tree order.
    pub members: Vec<ViewId>,
    /// Eligible preferred entries in tree order.
    pub preferred: Vec<ViewId>,
    /// The first authored preference when the entry is gated.
    pub authored: Option<ViewId>,
    /// Keys the owner handles.
    pub policy: FocusPolicy,
    /// Whether a nonmember structural child can take focus independently.
    pub structural: bool,
}

/// A cut before a surviving child, or after all the parent's children.
#[derive(Clone, Copy, Debug)]
pub struct FocusGap<K> {
    /// The surviving structural parent.
    pub parent: K,
    /// The current anchor in that parent, if one survived.
    pub successor: Option<K>,
}

/// A structural fact reader for the tree prior to publication.
pub trait FormerFocusTree {
    /// The caller's generation-checked identity.
    type Key: Copy + Ord;
    /// Parent and child ordinal in the former tree.
    fn position(&self, key: Self::Key) -> Option<(Self::Key, usize)>;
    /// The former child ids in reading order.
    fn children(&self, parent: Self::Key) -> &[ViewId];
}

/// Resolve former positions against the settled revision.
pub fn resolve_focus_gaps<T: FormerFocusTree>(
    old: &T,
    held: &BTreeMap<T::Key, FocusGap<T::Key>>,
    gone: impl IntoIterator<Item = T::Key>,
    exists: impl Fn(T::Key) -> bool,
    successor: impl Fn(ViewId, T::Key) -> Option<T::Key>,
    mut read: impl FnMut(bool),
) -> BTreeMap<T::Key, FocusGap<T::Key>> {
    let mut highest = BTreeMap::new();
    for key in gone {
        let mut visited = Vec::new();
        let mut current = key;
        let position = loop {
            if let Some(&found) = highest.get(&current) {
                break found;
            }
            read(true);
            visited.push(current);
            let Some(position) = old.position(current) else {
                break None;
            };
            if exists(position.0) {
                break Some(position);
            }
            current = position.0;
        };
        highest.extend(visited.into_iter().map(|key| (key, position)));
    }
    let mut old_slots = BTreeMap::<T::Key, BTreeMap<usize, Vec<T::Key>>>::new();
    for (&key, &position) in &highest {
        if let Some((parent, slot)) = position {
            old_slots.entry(parent).or_default().entry(slot).or_default().push(key);
        }
    }

    let mut gaps = BTreeMap::new();
    let mut lifted = BTreeMap::new();
    for (&key, &gap) in held {
        if exists(key) || highest.contains_key(&key) {
            continue;
        }
        if !exists(gap.parent) {
            lifted.insert(key, gap.parent);
        } else if let Some((parent, slot)) = gap.successor.and_then(|anchor| old.position(anchor)) {
            old_slots.entry(parent).or_default().entry(slot).or_default().push(key);
        } else {
            gaps.insert(key, FocusGap { parent: gap.parent, successor: None });
        }
    }
    for (parent, slots) in old_slots {
        let children = old.children(parent);
        let (mut cursor, mut anchor) = (0, None);
        for (slot, keys) in slots {
            if anchor.is_none_or(|(prior, _)| prior < slot) {
                cursor = cursor.max(slot);
                anchor = children[cursor..].iter().find_map(|&id| {
                    let old = cursor;
                    cursor += 1;
                    read(false);
                    successor(id, parent).map(|next| (old, next))
                });
            }
            let successor = anchor.map(|(_, key)| key);
            gaps.extend(keys.into_iter().map(|key| (key, FocusGap { parent, successor })));
        }
    }

    for (key, parent) in lifted {
        if let Some(gap) = gaps.get(&parent).copied() {
            gaps.insert(key, gap);
        }
    }
    gaps
}

/// Summary of one committed DOM batch consumed by scene/focus receipt publication.
#[derive(Debug, Clone, Default)]
pub struct DomCommit {
    /// Epoch after this commit.
    pub epoch: u64,
    /// Nodes created and still live.
    pub created: Vec<NodeKey>,
    /// Nodes destroyed (including subtrees).
    pub destroyed: Vec<NodeKey>,
    /// Live nodes whose props, style, or children changed.
    pub touched: Vec<NodeKey>,
    /// Live nodes rebound for a new mount.
    pub renewed: Vec<NodeKey>,
    /// Live nodes whose `display` changed.
    pub display_changed: Vec<NodeKey>,
    /// Whether any change can move geometry.
    pub layout_invalidated: bool,
}

/// Opaque watcher for one node's ordered child list.
pub trait ChildListWatch: std::fmt::Debug {
    /// Whether this watch belongs to `owner_token`.
    fn owner_token(&self) -> usize;
    /// Advance seen state and report whether the child list changed.
    fn changed(&mut self) -> bool;
}

/// Trivial watch for DOMs that do not expose arena-level child-list clocks.
#[derive(Debug)]
pub struct StaticChildListWatch {
    owner: usize,
    changed: bool,
}

impl StaticChildListWatch {
    pub fn new(owner: usize) -> Self {
        Self { owner, changed: false }
    }
}

impl ChildListWatch for StaticChildListWatch {
    fn owner_token(&self) -> usize {
        self.owner
    }
    fn changed(&mut self) -> bool {
        std::mem::replace(&mut self.changed, false)
    }
}

/// Wrapper stored in [`crate::InputBindings`] to observe child-list edits.
#[derive(Debug)]
pub struct ChildListRevision(Box<dyn ChildListWatch>);

impl ChildListRevision {
    pub fn new(watch: Box<dyn ChildListWatch>) -> Self {
        Self(watch)
    }

    pub fn belongs_to(&self, dom: &dyn SceneDom) -> bool {
        let token = dom.child_list_owner_token();
        token != 0 && self.0.owner_token() == token
    }

    pub fn changed(&mut self) -> bool {
        self.0.changed()
    }
}

/// A button's invocation target and action resolved over any [`SceneDom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneInvocation {
    pub target: NodeKey,
    pub action: DialogAction,
}

impl SceneInvocation {
    /// First live element with `id == name` in tree order.
    pub fn element(dom: &dyn SceneDom, name: &str) -> Option<NodeKey> {
        if name.is_empty() {
            return None;
        }
        let mut keys = dom.find_by_id(name);
        if keys.len() <= 1 {
            return keys.pop().filter(|k| dom.node_by_key(*k).is_some());
        }
        // Multiple matches: pick first in preorder from roots.
        let mut stack = dom.roots();
        stack.reverse();
        while let Some(id) = stack.pop() {
            let Some(n) = dom.node(id) else { continue };
            if n.props.str(PropId::Id) == Some(name) {
                return Some(n.key);
            }
            let children = n.children();
            stack.extend(children.into_iter().rev());
        }
        None
    }

    /// What `source` invokes now; `None` when not a button or invokes nothing.
    pub fn of(dom: &dyn SceneDom, source: &SceneNode<'_>) -> Option<Self> {
        let button = source.node_type == NodeType::Pressable
            || ControlKind::of(source.node_type, source.props) == Some(ControlKind::Button);
        if !button {
            return None;
        }
        let named_by = |prop| source.props.str(prop).filter(|name| !name.is_empty());
        if let Some(name) = named_by(PropId::Commandfor) {
            let key = Self::element(dom, name)?;
            let commanded = dom.node_by_key(key)?;
            let popover = commanded.props.get(PropId::Popover).is_some();
            let dialog = commanded.props.str(PropId::SemanticTag) == Some("dialog");
            let command = source.props.str(PropId::Command)?;
            let action = if popover && command.eq_ignore_ascii_case("show-popover") {
                DialogAction::Show
            } else if popover && command.eq_ignore_ascii_case("hide-popover") {
                DialogAction::Hide
            } else if popover && command.eq_ignore_ascii_case("toggle-popover") {
                DialogAction::Toggle
            } else if dialog && command.eq_ignore_ascii_case("show-modal") {
                DialogAction::ShowModal
            } else if dialog && command.eq_ignore_ascii_case("close") {
                DialogAction::Close
            } else {
                return None;
            };
            return Some(Self { target: commanded.key, action });
        }
        let key = Self::element(dom, named_by(PropId::Popovertarget)?)?;
        let popover = dom.node_by_key(key)?;
        popover.props.get(PropId::Popover)?;
        let action = match source.props.str(PropId::Popovertargetaction) {
            Some(a) if a.eq_ignore_ascii_case("show") => DialogAction::Show,
            Some(a) if a.eq_ignore_ascii_case("hide") => DialogAction::Hide,
            _ => DialogAction::Toggle,
        };
        Some(Self { target: popover.key, action })
    }

    /// Whether activating it opens its target (`show`, `toggle`, `show-modal`).
    pub fn opens(&self) -> bool {
        !matches!(self.action, DialogAction::Hide | DialogAction::Close)
    }
}

/// Borrowed view of a live node inside any [`SceneDom`].
#[derive(Clone, Copy)]
pub struct SceneNode<'a> {
    dom: &'a dyn SceneDom,
    pub id: u32,
    pub key: NodeKey,
    pub node_type: NodeType,
    pub parent: Option<u32>,
    pub props: &'a PropList,
    pub style: &'a StyleProps,
    pub frame: Frame,
    pub is_root: bool,
}

impl<'a> SceneNode<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dom: &'a dyn SceneDom,
        id: u32,
        key: NodeKey,
        node_type: NodeType,
        parent: Option<u32>,
        props: &'a PropList,
        style: &'a StyleProps,
        frame: Frame,
        is_root: bool,
    ) -> Self {
        Self { dom, id, key, node_type, parent, props, style, frame, is_root }
    }

    pub fn children(&self) -> Vec<u32> {
        self.dom.children_of(self.id)
    }

    pub fn child_nodes(&self) -> Vec<SceneNode<'a>> {
        self.dom.children_of(self.id).into_iter().filter_map(|id| self.dom.node(id)).collect()
    }

    pub fn is_inline_run(&self) -> bool {
        self.dom.is_inline_run(self.id)
    }

    pub fn symbol_color_said(&self) -> bool {
        self.dom.symbol_color_said(self.id)
    }

    pub fn text_color(&self) -> ColorValue {
        self.dom.text_color(self.id)
    }

    pub fn text_style(&self) -> TextStyle {
        self.dom.text_style(self.id)
    }

    pub fn text_runs(&self) -> Vec<TextRun<'a>> {
        self.dom.text_runs(self.id)
    }

    pub fn paragraph(&self) -> Paragraph {
        self.dom.paragraph(self.id)
    }

    pub fn computed(&self, row: StyleId) -> RowValue<'a> {
        static DEFAULT: OnceLock<StyleProps> = OnceLock::new();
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

    pub fn facts(&self) -> NodeFacts<'a> {
        NodeFacts {
            id: self.id,
            node_type: self.node_type,
            style: self.style,
            props: self.props,
            has_looks: self.dom.has_looks(self.id),
            is_root: self.is_root,
            inline_run: self.is_inline_run(),
            symbol_color: self.symbol_color_said(),
        }
    }

    pub fn bar_facts(&self, press: bool, opens: bool, back: Option<&str>) -> u32 {
        let unseen =
            self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible;
        bars::fact::of(&self.facts(), press, opens, back)
            | if unseen { bars::fact::HIDDEN } else { 0 }
    }

    pub fn watch_child_list(&self) -> ChildListRevision {
        ChildListRevision::new(self.dom.watch_child_list(self.key.index))
    }

    pub fn focus_rank(&self) -> Option<i64> {
        self.props.get(PropId::TabIndex).and_then(PropValue::as_int)
    }

    pub fn focusable(&self) -> bool {
        self.props.bool(PropId::Focusable).unwrap_or_else(|| {
            matches!(self.node_type, NodeType::Pressable | NodeType::TextInput)
                || ControlKind::of(self.node_type, self.props).is_some_and(|kind| {
                    !matches!(kind, ControlKind::Progress | ControlKind::ProgressBar)
                })
        })
    }

    pub fn focus_hidden(&self) -> bool {
        self.style.display == Display::None
            || self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible
    }

    pub fn focus_inert(&self) -> bool {
        self.style.display == Display::None || self.props.bool(PropId::Inert) == Some(true)
    }

    pub fn focus_preferred(&self) -> bool {
        if ControlKind::of(self.node_type, self.props) == Some(ControlKind::Radio) {
            return self.props.bool(PropId::Checked) == Some(true);
        }
        let role = self.props.str(PropId::AccessibilityRole).unwrap_or("");
        ROLE_KEYS.iter().any(|row| {
            row.tab_entry.is_some_and(|entry| self.props.bool(entry) == Some(true))
                && row.member_roles.contains(&role)
        })
    }

    pub fn focus_policy(&self) -> Option<FocusPolicy> {
        let vertical = self.props.str(PropId::AccessibilityOrientation) == Some("vertical");
        let container =
            self.props.str(PropId::AccessibilityActiveDescendant).is_some_and(|id| !id.is_empty());
        if self.props.str(PropId::AccessibilityRole) == Some("toolbar") {
            let axis = if vertical { RoleAxis::Vertical } else { RoleAxis::Horizontal };
            return Some(FocusPolicy {
                axis,
                wraps: false,
                ends: true,
                press: false,
                discoverable: true,
                fallback: false,
                container,
            });
        }
        let row = role_keys_of(self)?;
        let axis = if row.orientation && vertical { RoleAxis::Vertical } else { row.axis };
        Some(FocusPolicy {
            axis,
            wraps: row.wraps,
            ends: row.ends,
            press: row.press,
            discoverable: false,
            fallback: row.role == "menu",
            container,
        })
    }
}

fn role_keys_of(node: &SceneNode<'_>) -> Option<&'static RoleKeys> {
    let role = node.props.str(PropId::AccessibilityRole)?;
    ROLE_KEYS.iter().find(|row| row.role == role)
}

fn is_toolbar(node: &SceneNode<'_>) -> bool {
    node.props.str(PropId::AccessibilityRole) == Some("toolbar")
}

fn radio_name<'a>(node: &SceneNode<'a>) -> Option<&'a str> {
    (ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio))
        .then(|| node.props.str(PropId::Name).unwrap_or(""))
}

/// Object-safe DOM trait consumed by `exact-scene`, `exact-scene-images`, and `exact-scene-focus`.
pub trait SceneDom {
    fn incarnation(&self) -> u64;
    fn epoch(&self) -> u64;
    fn publication_serial(&self) -> u64;
    fn roots(&self) -> Vec<u32>;
    fn root_slots(&self) -> Vec<u32>;
    fn live_slots(&self) -> Vec<u32>;
    fn node(&self, id: u32) -> Option<SceneNode<'_>>;
    fn node_by_key(&self, key: NodeKey) -> Option<SceneNode<'_>>;
    fn key_of(&self, id: u32) -> Option<NodeKey>;
    fn slot_of(&self, id: u32) -> Option<u32>;
    fn slot_id(&self, slot: u32) -> u32;
    fn slot_key(&self, slot: u32) -> NodeKey;
    fn slot_is_root(&self, slot: u32) -> bool;
    fn slot_parent(&self, slot: u32) -> Option<u32>;
    fn slot_children(&self, slot: u32) -> Vec<u32>;
    fn slot_props(&self, slot: u32) -> &PropList;
    fn slot_cover(&self, slot: u32) -> Option<HostCover>;
    fn slot_is_inline_run(&self, slot: u32) -> bool;
    fn slot_node_type(&self, slot: u32) -> NodeType;
    fn children_of(&self, id: u32) -> Vec<u32>;
    fn env(&self) -> Env;
    fn env_of(&self, id: u32) -> Env;
    fn has_prop(&self, prop: PropId) -> bool;
    fn find_by_id(&self, name: &str) -> Vec<NodeKey>;
    fn receipts_since(&self, epoch: u64) -> Option<Vec<DomCommit>>;
    fn layouts_since(&self, serial: u64) -> Option<Vec<NodeKey>>;
    fn replaced_since(&self, since: u64) -> Vec<(u64, Vec<(NodeKey, NodeKey)>)>;
    fn block_roots(&self) -> Vec<NodeKey>;
    fn paint_order(&self) -> Vec<(u32, Placed)>;
    fn paint_order_own(&self, id: u32) -> Option<Own>;
    fn paint_order_reusing(
        &self,
        known: &mut dyn FnMut(u32) -> Option<Potentials>,
    ) -> Vec<(u32, Placed, Potentials)>;
    fn text_color(&self, id: u32) -> ColorValue;
    fn text_style(&self, id: u32) -> TextStyle;
    fn text_runs(&self, id: u32) -> Vec<TextRun<'_>>;
    fn paragraph(&self, id: u32) -> Paragraph;
    fn text_measurement(&self, id: u32) -> Option<TextMetrics>;
    fn is_inline_run(&self, id: u32) -> bool;
    fn symbol_color_said(&self, id: u32) -> bool;
    fn has_looks(&self, id: u32) -> bool;
    fn is_route(&self, id: u32) -> bool;
    fn route_bar(&self, id: u32, pressed: &dyn Fn(u32) -> bool) -> Option<HeaderShape<u32>>;
    fn bar_text(&self, id: u32) -> Option<String>;
    fn watch_child_list(&self, slot: u32) -> Box<dyn ChildListWatch>;
    fn child_list_owner_token(&self) -> usize;

    fn role_focus_owner(&self, view: u32) -> Option<u32> {
        role_focus_owner(self, view)
    }

    fn role_focus_fallback(&self, view: u32) -> Option<u32> {
        role_focus_fallback(self, view)
    }

    fn role_focus_members(&self, owner: u32, visit: &mut dyn FnMut()) -> Option<FocusMembers> {
        default_role_focus_members(self, owner, visit)
    }

    fn radio_group_from(&self, first: u32, candidates: &mut dyn Iterator<Item = u32>) -> Vec<u32> {
        default_radio_group_from(self, first, candidates)
    }

    fn radio_focus_members(&self, members: Vec<u32>) -> Option<FocusMembers> {
        default_radio_focus_members(self, members)
    }
}

/// Pure default paint-order computation for any [`SceneDom`].
pub fn default_paint_order_own(dom: &(impl SceneDom + ?Sized), id: u32) -> Option<Own> {
    let n = dom.node(id)?;
    let beside_exclusion = n.parent.and_then(|p| dom.node(p)).is_some_and(|p| {
        p.children().into_iter().any(|c| {
            dom.node(c).is_some_and(|cn| {
                cn.style.mask.has(StyleId::ShapeOutside) && cn.style.display != Display::None
            })
        })
    });
    let holds_layout_transition = n
        .children()
        .into_iter()
        .any(|c| dom.node(c).is_some_and(|cn| cn.style.mask.has(StyleId::LayoutTransition)));
    Some(po::own_from(po::Facts {
        style: n.style,
        props: n.props,
        kind: n.node_type,
        root: n.is_root,
        parent_display: n.parent.and_then(|p| dom.node(p)).map(|p| p.style.display),
        beside_exclusion,
        holds_layout_transition,
    }))
}

/// Pure default incremental paint-order walk for any [`SceneDom`].
pub fn default_paint_order_reusing(
    dom: &(impl SceneDom + ?Sized),
    known: &mut dyn FnMut(u32) -> Option<Potentials>,
) -> Vec<(u32, Placed, Potentials)> {
    fn walk(
        dom: &(impl SceneDom + ?Sized),
        id: u32,
        out: &mut Vec<(u32, Placed, Potentials)>,
        known: &mut dyn FnMut(u32) -> Option<Potentials>,
    ) -> Potentials {
        let Some(node) = dom.node(id) else {
            return Potentials::default();
        };
        let children = node.children();
        let mut child_data = Vec::with_capacity(children.len());
        for child in children {
            let own = default_paint_order_own(dom, child).unwrap_or_default();
            let pot = match known(child) {
                Some(p) => p,
                None => walk(dom, child, out, known),
            };
            child_data.push((child, own, pot));
        }
        let pairs: Vec<(Own, Potentials)> = child_data.iter().map(|&(_, o, p)| (o, p)).collect();
        let isolated = po::decide(&pairs);
        let mut records = Vec::with_capacity(child_data.len());
        for ((cid, own, pot), iso) in child_data.into_iter().zip(isolated) {
            out.push((
                cid,
                Placed { isolated: iso, rank: po::rank(&own, iso), policy: own.policy },
                pot,
            ));
            records.push(po::Child { own, isolated: iso, potentials: pot });
        }
        po::potentials(&records)
    }
    let mut out = Vec::new();
    for root in dom.roots() {
        let own_root = default_paint_order_own(dom, root).unwrap_or_default();
        let pot = walk(dom, root, &mut out, known);
        out.push((
            root,
            Placed { isolated: false, rank: po::rank(&own_root, false), policy: own_root.policy },
            pot,
        ));
    }
    out
}

fn role_member(dom: &(impl SceneDom + ?Sized), view: u32, row: &RoleKeys) -> bool {
    let Some(node) = dom.node(view) else {
        return false;
    };
    let role = node.props.str(PropId::AccessibilityRole).unwrap_or("");
    let link = node.props.str(PropId::Href).is_some()
        && (node.node_type == NodeType::Pressable || node.is_inline_run());
    row.member_roles
        .iter()
        .any(|member| member.strip_suffix('*').map_or(role == *member, |p| role.starts_with(p)))
        || row.member_tags.iter().any(|tag| match *tag {
            "button" => {
                !link
                    && ((node.node_type == NodeType::Pressable
                        && node.props.str(PropId::SemanticTag).is_none_or(|t| t == "button"))
                        || ControlKind::of(node.node_type, node.props) == Some(ControlKind::Button))
            }
            "a[href]" => link,
            _ => false,
        })
}

fn role_group(
    dom: &(impl SceneDom + ?Sized),
    view: u32,
    children: bool,
) -> Option<(u32, &'static RoleKeys)> {
    let member = dom.node(view)?;
    let mut at = member.parent;
    if children {
        let parent = at.and_then(|id| dom.node(id))?;
        return ROLE_KEYS
            .iter()
            .find(|r| {
                !r.descendants
                    && parent.props.str(PropId::AccessibilityRole) == Some(r.role)
                    && role_member(dom, view, r)
            })
            .map(|row| (parent.id, row));
    }
    if ROLE_KEYS
        .iter()
        .any(|r| r.descendants && member.props.str(PropId::AccessibilityRole) == Some(r.role))
    {
        return None;
    }
    while let Some(id) = at {
        let node = dom.node(id)?;
        if let Some(row) = ROLE_KEYS
            .iter()
            .find(|r| r.descendants && node.props.str(PropId::AccessibilityRole) == Some(r.role))
        {
            return role_member(dom, view, row).then_some((id, row));
        }
        at = node.parent;
    }
    None
}

fn role_eligible(dom: &(impl SceneDom + ?Sized), view: u32) -> bool {
    let Some(node) = dom.node(view) else {
        return false;
    };
    if node.props.bool(PropId::Disabled) == Some(true)
        || node.props.bool(PropId::AccessibilityDisabled) == Some(true)
        || node.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible
    {
        return false;
    }
    let mut at = Some(view);
    while let Some(id) = at {
        let Some(node) = dom.node(id) else {
            return false;
        };
        if node.style.display == Display::None || node.props.bool(PropId::Inert) == Some(true) {
            return false;
        }
        at = node.parent;
    }
    true
}

fn role_focus_owner(dom: &(impl SceneDom + ?Sized), view: u32) -> Option<u32> {
    let node = dom.node(view)?;
    if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio) {
        return None;
    }
    let role = role_group(dom, view, true).or_else(|| role_group(dom, view, false));
    if let Some((owner, _)) = role.filter(|(_, row)| row.role != "menu") {
        return Some(owner);
    }
    if let Some(parent) = node.parent.and_then(|id| dom.node(id)).filter(is_toolbar) {
        if node.focusable() || node.focus_policy().is_some() {
            return Some(parent.id);
        }
    }
    role.map(|(owner, _)| owner)
}

fn role_focus_fallback(dom: &(impl SceneDom + ?Sized), view: u32) -> Option<u32> {
    role_group(dom, view, false).filter(|(_, row)| row.role == "menu").map(|(owner, _)| owner)
}

fn default_role_focus_members(
    dom: &(impl SceneDom + ?Sized),
    owner: u32,
    visit: &mut dyn FnMut(),
) -> Option<FocusMembers> {
    let node = dom.node(owner)?;
    let policy = node.focus_policy()?;
    let row = role_keys_of(&node);
    let descendants = row.is_some_and(|r| r.descendants);
    let mut stack: Vec<_> = node.child_nodes().into_iter().rev().collect();
    let mut candidates = Vec::new();
    while let Some(n) = stack.pop() {
        if descendants && !role_keys_of(&n).is_some_and(|r| r.descendants) {
            stack.extend(n.child_nodes().into_iter().rev());
        }
        candidates.push(n);
    }
    let mut members = Vec::new();
    let mut preferred = Vec::new();
    let mut authored = None;
    let mut structural = false;
    for candidate in candidates {
        visit();
        let candidate_owner = if policy.fallback {
            role_focus_fallback(dom, candidate.id)
        } else {
            role_focus_owner(dom, candidate.id)
        };
        if candidate_owner == Some(owner) {
            members.push(candidate.id);
            if row
                .and_then(|row| row.tab_entry)
                .is_some_and(|entry| candidate.props.bool(entry) == Some(true))
            {
                authored.get_or_insert(candidate.id);
                if candidate.focus_rank().is_none_or(|rank| rank >= 0)
                    && role_eligible(dom, candidate.id)
                {
                    preferred.push(candidate.id);
                }
            }
        } else if candidate.parent == Some(owner) {
            structural = true;
        }
    }
    Some(FocusMembers { owner, members, preferred, authored, policy, structural })
}

fn default_radio_group_from(
    dom: &(impl SceneDom + ?Sized),
    view: u32,
    candidates: &mut dyn Iterator<Item = u32>,
) -> Vec<u32> {
    let Some(name) = dom.node(view).and_then(|node| radio_name(&node).map(str::to_owned)) else {
        return vec![];
    };
    if name.is_empty() {
        return vec![view];
    }
    let roots = dom.roots();
    let mut ordered: Vec<_> = candidates
        .filter_map(|id| {
            let node = dom.node(id)?;
            (radio_name(&node) == Some(name.as_str())).then_some(())?;
            let mut at = node;
            let mut path = Vec::new();
            while let Some(parent) = at.parent {
                let p_children = dom.children_of(parent);
                let pos = p_children.iter().position(|&c| c == at.id)?;
                path.push(pos);
                at = dom.node(parent)?;
            }
            let root = roots.iter().position(|&r| r == at.id)?;
            path.push(root);
            path.reverse();
            Some((path, id))
        })
        .collect();
    ordered.sort_unstable();
    ordered.dedup();
    let members: Vec<_> = ordered.into_iter().map(|(_, id)| id).collect();
    if members.contains(&view) {
        members
    } else {
        vec![view]
    }
}

fn default_radio_focus_members(
    dom: &(impl SceneDom + ?Sized),
    members: Vec<u32>,
) -> Option<FocusMembers> {
    let &first = members.first().filter(|_| members.len() > 1)?;
    let reachable = |id| {
        let Some(mut at) = dom.node(id) else {
            return false;
        };
        if at.focus_rank().is_some_and(|rank| rank < 0) {
            return false;
        }
        loop {
            if at.focus_inert() {
                return false;
            }
            let Some(parent) = at.parent else { return true };
            let Some(node) = dom.node(parent) else {
                return false;
            };
            at = node;
        }
    };
    let owner = members.iter().copied().find(|&id| reachable(id)).unwrap_or(first);
    let preferred = members
        .iter()
        .copied()
        .filter(|&id| {
            dom.node(id).is_some_and(|node| {
                node.focus_preferred()
                    && node.focus_rank().is_none_or(|rank| rank >= 0)
                    && role_eligible(dom, id)
            })
        })
        .collect();
    let policy = FocusPolicy {
        axis: RoleAxis::Both,
        wraps: true,
        ends: false,
        press: true,
        discoverable: false,
        fallback: false,
        container: false,
    };
    Some(FocusMembers { owner, members, preferred, authored: None, policy, structural: false })
}
