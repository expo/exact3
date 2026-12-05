//! Pure focus-order and gap reference over [`WebDom`] for `scene/focus` tests
//! (LLP 1177.024, LLP 1210.000 D1).
#![allow(dead_code)]
use exact_engine_api::host_seams::web_runtime::{WebDom, WebNodeRef};
use exact_scene::dom::{
    resolve_focus_gaps, FocusGap, FocusMembers, FocusPolicy, FormerFocusTree, SceneDom,
};
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::{PropList, PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId, RoleAxis, RoleKeys, ROLE_KEYS};
use exact_style_api::{Direction, Display, StyleId, Visibility};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleStep {
    pub group: ViewId,
    pub role: &'static str,
    pub order: Vec<ViewId>,
    pub press: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleStop {
    pub group: ViewId,
    pub role: &'static str,
    pub held: bool,
    pub order: Vec<ViewId>,
}

pub trait NodeFocusExt {
    fn focus_rank(&self) -> Option<i64>;
    fn focusable(&self) -> bool;
    fn focus_hidden(&self) -> bool;
    fn focus_inert(&self) -> bool;
}

impl NodeFocusExt for WebNodeRef<'_> {
    fn focus_rank(&self) -> Option<i64> {
        self.props.get(PropId::TabIndex).and_then(PropValue::as_int)
    }

    fn focusable(&self) -> bool {
        self.props.bool(PropId::Focusable).unwrap_or_else(|| {
            matches!(self.node_type, NodeType::Pressable | NodeType::TextInput)
                || ControlKind::of(self.node_type, self.props).is_some_and(|kind| {
                    !matches!(kind, ControlKind::Progress | ControlKind::ProgressBar)
                })
        })
    }

    fn focus_hidden(&self) -> bool {
        self.style.display == Display::None
            || self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible
    }

    fn focus_inert(&self) -> bool {
        self.style.display == Display::None || self.props.bool(PropId::Inert) == Some(true)
    }
}

fn radio_name<'a>(node: &WebNodeRef<'a>) -> Option<&'a str> {
    (ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio))
        .then(|| node.props.str(PropId::Name).filter(|n| !n.is_empty()))
        .flatten()
}

pub trait DomFocusExt {
    fn preorder_where(
        &self,
        roots: &[ViewId],
        pred: impl Fn(NodeType, &PropList) -> bool,
    ) -> Vec<ViewId>;
    fn radio_group(&self, view: ViewId) -> Vec<ViewId>;
    fn radio_step(&self, view: ViewId, forward: bool) -> Option<ViewId>;
    fn radio_value(&self, view: ViewId) -> String;
    fn role_step_order(&self, view: ViewId, key: &str, axis: Option<RoleAxis>) -> Option<RoleStep>;
    fn role_step(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<RoleAxis>,
        can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<(ViewId, bool)>;
    fn role_tab_order(&self, view: ViewId, focused: Option<ViewId>) -> Option<RoleStop>;
    fn role_tab_stop(
        &self,
        view: ViewId,
        focused: Option<ViewId>,
        can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<bool>;
    fn focus_order(&self, root: ViewId, inactive: &[ViewId]) -> FocusOrder<'_>;
}

fn role_member(dom: &WebDom, view: ViewId, row: &RoleKeys) -> bool {
    let Some(node) = dom.node(view) else {
        return false;
    };
    if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio) {
        return false;
    }
    let role = node.props.str(PropId::AccessibilityRole).unwrap_or("");
    let link = node.props.str(PropId::Href).is_some()
        && (node.node_type == NodeType::Pressable || node.is_inline_run());
    row.member_roles
        .iter()
        .any(|m| m.strip_suffix('*').map_or(role == *m, |prefix| role.starts_with(prefix)))
        || row.member_tags.iter().any(|tag| match *tag {
            "button" => {
                !link
                    && (node.node_type == NodeType::Pressable
                        && node.props.str(PropId::SemanticTag).is_none_or(|t| t == "button")
                        || ControlKind::of(node.node_type, node.props) == Some(ControlKind::Button))
            }
            "a[href]" => link,
            _ => false,
        })
}

fn role_group(dom: &WebDom, view: ViewId, children: bool) -> Option<(ViewId, &'static RoleKeys)> {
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

fn role_members(dom: &WebDom, group: ViewId, row: &RoleKeys) -> Vec<ViewId> {
    let Some(node) = dom.node(group) else {
        return Vec::new();
    };
    let candidates = if row.descendants {
        dom.preorder_where(&node.children(), |_, _| true)
    } else {
        node.children()
    };
    candidates
        .into_iter()
        .filter(|id| role_group(dom, *id, !row.descendants).is_some_and(|(o, _)| o == group))
        .collect()
}

fn role_eligible(dom: &WebDom, view: ViewId) -> bool {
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

impl DomFocusExt for WebDom {
    fn preorder_where(
        &self,
        roots: &[ViewId],
        pred: impl Fn(NodeType, &PropList) -> bool,
    ) -> Vec<ViewId> {
        let mut out = Vec::new();
        let mut stack: Vec<ViewId> = roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let Some(n) = self.node(id) else { continue };
            if pred(n.node_type, n.props) {
                out.push(id);
            }
            for &c in n.child_ids().iter().rev() {
                stack.push(c);
            }
        }
        out
    }

    fn radio_group(&self, view: ViewId) -> Vec<ViewId> {
        let all = self.preorder_where(&SceneDom::roots(self), |_, _| true);
        SceneDom::radio_group_from(self, view, &mut all.into_iter())
    }

    fn radio_step(&self, view: ViewId, forward: bool) -> Option<ViewId> {
        let group = self.radio_group(view);
        let at = group.iter().position(|id| *id == view)?;
        let n = group.len();
        (1..n)
            .map(|i| group[if forward { (at + i) % n } else { (at + n - i) % n }])
            .find(|id| self.node(*id).is_some_and(|r| r.props.bool(PropId::Disabled) != Some(true)))
    }

    fn radio_value(&self, view: ViewId) -> String {
        self.node(view)
            .and_then(|r| r.props.str(PropId::Value).map(str::to_owned))
            .unwrap_or_else(|| "on".into())
    }

    fn role_step_order(&self, view: ViewId, key: &str, axis: Option<RoleAxis>) -> Option<RoleStep> {
        let (group, row, forward) = [true, false].into_iter().find_map(|children| {
            let (group, row) = role_group(self, view, children)?;
            let node = self.node(group)?;
            let vertical = row.orientation
                && node.props.str(PropId::AccessibilityOrientation) == Some("vertical");
            let axis = axis.unwrap_or(if vertical { RoleAxis::Vertical } else { row.axis });
            let rtl = node.computed_row(StyleId::Direction, |s| s.direction) == Direction::Rtl;
            let forward = match key {
                "ArrowDown" if axis != RoleAxis::Horizontal => Some(true),
                "ArrowUp" if axis != RoleAxis::Horizontal => Some(false),
                "ArrowRight" if axis != RoleAxis::Vertical => Some(!rtl),
                "ArrowLeft" if axis != RoleAxis::Vertical => Some(rtl),
                "Home" | "End" if row.ends => None,
                _ => return None,
            };
            Some((group, row, forward))
        })?;
        let members = role_members(self, group, row);
        let at = members.iter().position(|id| *id == view)?;
        let (before, after) = (&members[..at], &members[at + 1..]);
        let around = |part: &[ViewId]| if row.wraps { part.to_vec() } else { Vec::new() };
        let order: Vec<ViewId> = match forward {
            Some(true) => after.iter().copied().chain(around(before)).collect(),
            Some(false) => {
                before.iter().rev().copied().chain(around(after).into_iter().rev()).collect()
            }
            None if key == "Home" => members,
            None => members.into_iter().rev().collect(),
        };
        Some(RoleStep {
            group,
            role: row.role,
            order: order.into_iter().filter(|id| role_eligible(self, *id)).collect(),
            press: row.press && forward.is_some(),
        })
    }

    fn role_step(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<RoleAxis>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<(ViewId, bool)> {
        let step = self.role_step_order(view, key, axis)?;
        let to = step.order.into_iter().find(|id| can_focus(*id)).unwrap_or(view);
        Some((to, step.press && to != view))
    }

    fn role_tab_order(&self, view: ViewId, focused: Option<ViewId>) -> Option<RoleStop> {
        let (group, row) =
            role_group(self, view, true).or_else(|| role_group(self, view, false))?;
        let stop = |held, order| RoleStop { group, role: row.role, held, order };
        let entry = row.tab_entry?;
        let allowed = |id| {
            self.node(id).is_some_and(|n| {
                n.props.get(PropId::TabIndex).and_then(|v| v.as_int()).is_none_or(|i| i >= 0)
            })
        };
        let all = role_members(self, group, row);
        if let Some(at) = focused.filter(|at| all.contains(at)) {
            return Some(stop(true, allowed(at).then_some(at).into_iter().collect()));
        }
        let (named, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|id| allowed(*id) && role_eligible(self, *id))
            .partition(|id| self.node(*id).is_some_and(|n| n.props.bool(entry) == Some(true)));
        Some(stop(false, named.into_iter().chain(rest).collect()))
    }

    fn role_tab_stop(
        &self,
        view: ViewId,
        focused: Option<ViewId>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<bool> {
        let stop = self.role_tab_order(view, focused)?;
        let stop = if stop.held {
            stop.order.first().copied()
        } else {
            stop.order.into_iter().find(|id| can_focus(*id))
        };
        Some(stop == Some(view))
    }

    fn focus_order(&self, root: ViewId, inactive: &[ViewId]) -> FocusOrder<'_> {
        let rows = self.preorder_where(&SceneDom::roots(self), |_, _| true);
        let mut order = FocusOrder {
            kernel: self,
            root,
            inactive: inactive.iter().copied().collect(),
            groups: BTreeMap::new(),
            owners: BTreeMap::new(),
            fallback: BTreeMap::new(),
            peers: BTreeMap::new(),
            preorder: rows.iter().enumerate().map(|(slot, &id)| (id, slot)).collect(),
            ranks: BTreeMap::new(),
        };
        for &id in &rows {
            let node = self.node(id).expect("preorder names a live node");
            if radio_name(&node).is_some() && !order.owners.contains_key(&id) {
                if let Some(group) = SceneDom::radio_focus_members(self, self.radio_group(id)) {
                    order.install(group, true);
                }
            }
            if let Some(group) = SceneDom::role_focus_members(self, id, &mut || {}) {
                order.install(group, false);
            }
        }
        for id in rows {
            if order.rank(id) > 0 {
                if let Some(scope) = order.rank_scope(id) {
                    order.ranks.entry(scope).or_default().push(id);
                }
            }
        }
        let preorder = &order.preorder;
        for entries in order.ranks.values_mut() {
            entries.sort_unstable_by_key(|&id| {
                let rank = self.node(id).and_then(|node| node.focus_rank()).unwrap_or(0);
                (rank, preorder[&id])
            });
        }
        order
    }
}

#[derive(Clone, Copy, Debug)]
pub enum FocusQuery<'a> {
    First,
    Last,
    Next(ViewId),
    Previous(ViewId),
    NextField(ViewId),
    Key(ViewId, &'a str),
}

pub struct FocusOrder<'a> {
    kernel: &'a WebDom,
    root: ViewId,
    inactive: BTreeSet<ViewId>,
    groups: BTreeMap<ViewId, FocusMembers>,
    owners: BTreeMap<ViewId, ViewId>,
    fallback: BTreeMap<ViewId, ViewId>,
    peers: BTreeMap<ViewId, FocusMembers>,
    preorder: BTreeMap<ViewId, usize>,
    ranks: BTreeMap<ViewId, Vec<ViewId>>,
}

#[derive(Clone, Copy)]
enum Cut {
    Node(ViewId),
    Gap(ViewId, usize),
}

enum KeyMove {
    Step(bool),
    End(bool),
    No,
}

fn key_move(key: &str, policy: FocusPolicy, direction: Direction) -> KeyMove {
    let rtl = direction == Direction::Rtl;
    match key {
        "ArrowDown" if policy.axis != RoleAxis::Horizontal => KeyMove::Step(true),
        "ArrowUp" if policy.axis != RoleAxis::Horizontal => KeyMove::Step(false),
        "ArrowRight" if policy.axis != RoleAxis::Vertical => KeyMove::Step(!rtl),
        "ArrowLeft" if policy.axis != RoleAxis::Vertical => KeyMove::Step(rtl),
        "Home" if policy.ends => KeyMove::End(false),
        "End" if policy.ends => KeyMove::End(true),
        _ => KeyMove::No,
    }
}

fn key_members(
    view: ViewId,
    key: &str,
    policy: FocusPolicy,
    direction: Direction,
    all: &[ViewId],
) -> Vec<ViewId> {
    let Some(at) = all.iter().position(|&id| id == view) else {
        return vec![];
    };
    let (before, after) = (&all[..at], &all[at + 1..]);
    match key_move(key, policy, direction) {
        KeyMove::Step(true) => {
            after.iter().chain(before.iter().filter(|_| policy.wraps)).copied().collect()
        }
        KeyMove::Step(false) => before
            .iter()
            .rev()
            .chain(after.iter().rev().filter(|_| policy.wraps))
            .copied()
            .collect(),
        KeyMove::End(false) => all.to_vec(),
        KeyMove::End(true) => all.iter().rev().copied().collect(),
        KeyMove::No => vec![],
    }
}

impl FocusOrder<'_> {
    fn install(&mut self, group: FocusMembers, peer: bool) {
        let owners = if group.policy.fallback { &mut self.fallback } else { &mut self.owners };
        owners.extend(group.members.iter().map(|&id| (id, group.owner)));
        let groups = if peer { &mut self.peers } else { &mut self.groups };
        groups.insert(group.owner, group);
    }

    fn group(&self, id: ViewId) -> Option<&FocusMembers> {
        self.peers.get(&id).or_else(|| self.groups.get(&id))
    }

    fn peer_owner(&self, id: ViewId) -> Option<ViewId> {
        let owner = self.owners.get(&id).copied()?;
        radio_name(&self.node(id))?;
        Some(owner)
    }

    fn node(&self, id: ViewId) -> WebNodeRef<'_> {
        self.kernel.node(id).expect("focus order uses a mounted node")
    }

    fn open(&self, id: ViewId) -> bool {
        !self.node(id).focus_inert() && !self.inactive.contains(&id)
    }

    fn nested(&self, id: ViewId) -> bool {
        id != self.root && self.open(id) && self.node(id).props.contains(PropId::Popover)
    }

    fn member(&self, id: ViewId) -> Option<ViewId> {
        self.owners.get(&id).or_else(|| self.fallback.get(&id)).copied().filter(|&o| o != id)
    }

    fn descends(&self, scope: ViewId, id: ViewId) -> bool {
        self.open(id)
            && self.member(id).is_none()
            && self.group(id).is_none_or(|group| group.structural)
            && (id == scope || !self.nested(id))
    }

    fn subtree(&self, scope: ViewId, root: ViewId, backward: bool, out: &mut Vec<ViewId>) {
        let start = out.len();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            out.push(id);
            if self.descends(scope, id) {
                pending.extend(self.node(id).child_ids().iter().rev().copied());
            }
        }
        if backward {
            out[start..].reverse();
        }
    }

    fn relative(&self, scope: ViewId, cut: Cut, backward: bool) -> Vec<ViewId> {
        let mut out = Vec::new();
        let mut at = match cut {
            Cut::Node(id) => {
                if !backward && self.descends(scope, id) {
                    for &child in self.node(id).child_ids() {
                        self.subtree(scope, child, false, &mut out);
                    }
                }
                id
            }
            Cut::Gap(parent, slot) => {
                let children = self.node(parent).children();
                if backward {
                    for &id in children[..slot].iter().rev() {
                        self.subtree(scope, id, true, &mut out);
                    }
                    out.push(parent);
                } else {
                    for &id in &children[slot..] {
                        self.subtree(scope, id, false, &mut out);
                    }
                }
                parent
            }
        };
        while at != scope {
            let node = self.node(at);
            let Some(parent) = node.parent else { break };
            let children = self.node(parent).children();
            let slot = children.iter().position(|&c| c == at).unwrap();
            if backward {
                for &id in children[..slot].iter().rev() {
                    self.subtree(scope, id, true, &mut out);
                }
                out.push(parent);
            } else {
                for &id in &children[slot + 1..] {
                    self.subtree(scope, id, false, &mut out);
                }
            }
            at = parent;
        }
        out
    }

    fn rank_scope(&self, id: ViewId) -> Option<ViewId> {
        if !self.eligible(id) && self.group(id).is_none() && !self.nested(id) {
            return None;
        }
        let mut at = id;
        let mut nested = None;
        loop {
            if !self.open(at) || self.member(at).is_some() {
                return None;
            }
            if at != id && self.nested(at) {
                nested.get_or_insert(at);
            }
            if at == self.root {
                return Some(nested.unwrap_or(at));
            }
            at = self.node(at).parent?;
        }
    }

    fn rank(&self, id: ViewId) -> i64 {
        self.node(id).focus_rank().unwrap_or(0)
    }

    fn eligible(&self, id: ViewId) -> bool {
        let node = self.node(id);
        !node.is_inline_run()
            && (node.focusable()
                || (node.focus_rank().is_some_and(|rank| rank >= 0)
                    && node.props.bool(PropId::Focusable) != Some(false)))
            && node.props.bool(PropId::Disabled) != Some(true)
            && !node.focus_hidden()
    }

    fn revealed_member(&self, id: ViewId, owner: ViewId, peer: bool) -> bool {
        let mut at = id;
        loop {
            if !self.open(at) {
                return false;
            }
            if (peer && at == self.root) || (!peer && at == owner) {
                return true;
            }
            let Some(parent) = self.node(at).parent else {
                return false;
            };
            at = parent;
        }
    }

    fn entry(&self, id: ViewId, out: &mut Vec<ViewId>) {
        let Some(group) = self.group(id).filter(|group| !group.policy.container) else {
            if self.eligible(id) {
                out.push(id);
            }
            return;
        };
        if group.members.iter().any(|&member| self.node(member).is_inline_run()) {
            return;
        }
        let peer = self.peers.contains_key(&id);
        let members = group
            .preferred
            .iter()
            .chain(group.members.iter().filter(|m| !group.preferred.contains(m)));
        for &member in members {
            let node = self.node(member);
            if (group.policy.fallback && self.member(member) != Some(id))
                || self.rank(member) < 0
                || node.focus_hidden()
                || [PropId::Disabled, PropId::AccessibilityDisabled]
                    .into_iter()
                    .any(|p| node.props.bool(p) == Some(true))
                || !self.revealed_member(member, id, peer)
            {
                continue;
            }
            if peer {
                if self.eligible(member) {
                    out.push(member);
                }
            } else {
                self.entry(member, out);
            }
        }
    }

    fn visit(
        &self,
        id: ViewId,
        scope: ViewId,
        backward: bool,
        structural: bool,
        out: &mut Vec<ViewId>,
    ) {
        if !self.open(id) || self.member(id).is_some() {
            return;
        }
        let nested = id != scope && self.nested(id) && (structural || self.rank(id) >= 0);
        if backward && nested {
            self.scan(id, None, backward, structural, out);
        }
        if self.rank(id) >= 0 {
            self.entry(id, out);
        }
        if !backward && nested {
            self.scan(id, None, backward, structural, out);
        }
    }

    fn scan(
        &self,
        scope: ViewId,
        cut: Option<Cut>,
        backward: bool,
        structural: bool,
        out: &mut Vec<ViewId>,
    ) {
        let ranks = self.ranks.get(&scope).map(Vec::as_slice).unwrap_or_default();
        let rank = cut.and_then(|cut| match cut {
            Cut::Node(id) if !structural && self.rank(id) > 0 => {
                ranks.iter().position(|&candidate| candidate == id)
            }
            _ => None,
        });
        if backward {
            if let Some(rank) = rank {
                for &id in ranks[..rank].iter().rev() {
                    self.visit(id, scope, true, false, out);
                }
                return;
            }
        } else if !structural && (cut.is_none() || rank.is_some()) {
            for &id in &ranks[rank.map_or(0, |rank| rank + 1)..] {
                self.visit(id, scope, false, false, out);
            }
        }
        let slots = if let Some(cut) = cut.filter(|_| rank.is_none()) {
            self.relative(scope, cut, backward)
        } else {
            let mut slots = Vec::new();
            self.subtree(scope, scope, backward, &mut slots);
            slots
        };
        for id in slots {
            if (scope == self.root || id != scope) && (structural || self.rank(id) == 0) {
                self.visit(id, scope, backward, structural, out);
            }
        }
        if backward && !structural {
            for &id in ranks.iter().rev() {
                self.visit(id, scope, true, false, out);
            }
        }
    }

    fn enclosing(
        &self,
        current: ViewId,
        gap: bool,
    ) -> Result<(ViewId, ViewId, bool, bool), ViewId> {
        let mut anchor = current;
        let mut containing = None;
        let mut structural = gap;
        let mut virtual_cut = gap;
        let mut member = None;
        let mut at = current;
        loop {
            if self.inactive.contains(&at) {
                return Err(current);
            }
            let peer = self.peer_owner(at).is_some();
            if !self.open(at)
                || peer
                || member == Some(at)
                || (gap && self.group(at).is_some() && (virtual_cut || at != anchor))
            {
                anchor = at;
                containing = None;
                structural = !self.open(at);
                virtual_cut = false;
            }
            member = self.member(at).or(member);
            if at == self.root {
                return Ok((containing.unwrap_or(at), anchor, structural, virtual_cut));
            }
            if (at != anchor || virtual_cut) && self.nested(at) {
                containing.get_or_insert(at);
                structural |= self.rank(at) < 0;
            }
            at = self.node(at).parent.ok_or(current)?;
        }
    }

    fn resume(
        &self,
        scope: ViewId,
        anchor: ViewId,
        cut: Cut,
        backward: bool,
        mut structural: bool,
        out: &mut Vec<ViewId>,
    ) {
        structural |= self.rank(anchor) < 0
            || !self.open(anchor)
            || (!self.eligible(anchor) && self.group(anchor).is_none());
        if !backward && matches!(cut, Cut::Node(_)) && self.nested(anchor) && scope != anchor {
            self.scan(anchor, None, false, structural, out);
        }
        let (mut scope, mut cut) = (scope, cut);
        loop {
            self.scan(scope, Some(cut), backward, structural, out);
            if scope == self.root {
                break;
            }
            let owner = scope;
            let Ok((outside, _, _, _)) = self.enclosing(owner, false) else {
                break;
            };
            scope = outside;
            structural |= self.rank(owner) < 0;
            cut = Cut::Node(owner);
            if backward && self.rank(owner) >= 0 && self.eligible(owner) {
                out.push(owner);
            }
        }
    }

    pub fn offers(&self, query: FocusQuery<'_>) -> Result<Vec<ViewId>, ViewId> {
        let mut out = Vec::new();
        match query {
            FocusQuery::First | FocusQuery::Last => {
                self.scan(self.root, None, matches!(query, FocusQuery::Last), false, &mut out);
            }
            FocusQuery::Next(id) | FocusQuery::Previous(id) | FocusQuery::NextField(id) => {
                let (mut scope, mut anchor, mut structural, _) = self.enclosing(id, false)?;
                if let Some(owner) = self.peer_owner(anchor).filter(|&owner| owner != anchor) {
                    (scope, anchor, structural, _) = self.enclosing(owner, false)?;
                }
                self.resume(
                    scope,
                    anchor,
                    Cut::Node(anchor),
                    matches!(query, FocusQuery::Previous(_)),
                    structural,
                    &mut out,
                );
                if matches!(query, FocusQuery::NextField(_)) {
                    out.retain(|&id| self.node(id).node_type == NodeType::TextInput);
                }
            }
            FocusQuery::Key(id, key) => self.composite_key(id, key, &mut out)?,
        }
        Ok(out)
    }

    pub fn gap_offers(
        &self,
        parent: ViewId,
        successor: Option<ViewId>,
        backward: bool,
    ) -> Result<Vec<ViewId>, ViewId> {
        let mut out = Vec::new();
        let (mut scope, mut anchor, mut structural, virtual_cut) = self.enclosing(parent, true)?;
        let mut cut = if virtual_cut {
            let children = self.node(parent).children();
            let slot = successor.map_or(children.len(), |id| {
                children.iter().position(|&c| c == id).unwrap_or(children.len())
            });
            Cut::Gap(parent, slot)
        } else {
            Cut::Node(anchor)
        };
        if matches!(cut, Cut::Node(_)) {
            if let Some(owner) = self.peer_owner(anchor).filter(|&owner| owner != anchor) {
                (scope, anchor, structural, _) = self.enclosing(owner, false)?;
                cut = Cut::Node(anchor);
            }
        }
        self.resume(scope, anchor, cut, backward, structural, &mut out);
        Ok(out)
    }

    fn composite_key(&self, id: ViewId, key: &str, out: &mut Vec<ViewId>) -> Result<(), ViewId> {
        if let Some(owner) = self.peer_owner(id) {
            let direction = self.node(owner).computed_row(StyleId::Direction, |s| s.direction);
            if let KeyMove::Step(forward) = key_move(key, self.peers[&owner].policy, direction) {
                out.extend(self.kernel.radio_step(id, forward));
            }
            return Ok(());
        }
        self.enclosing(id, false)?;
        let mut owners = [self.owners.get(&id), self.fallback.get(&id)];
        if owners[0].is_some_and(|owner| self.groups[owner].policy.discoverable) {
            owners.swap(0, 1);
        }
        let group = owners.into_iter().flatten().find_map(|&owner| {
            let group = &self.groups[&owner];
            let direction = self.node(owner).computed_row(StyleId::Direction, |s| s.direction);
            if matches!(key_move(key, group.policy, direction), KeyMove::No) {
                return None;
            }
            Some((owner, group, direction))
        });
        let Some((owner, group, direction)) = group else {
            return Ok(());
        };
        let mut at = Some(owner);
        while let Some(id) = at {
            if !self.open(id) {
                return Ok(());
            }
            if id == self.root {
                break;
            }
            at = self.node(id).parent;
        }
        let order = key_members(id, key, group.policy, direction, &group.members);
        for candidate in order {
            let node = self.node(candidate);
            if !self.revealed_member(candidate, owner, false)
                || node.focus_hidden()
                || node.props.bool(PropId::Disabled) == Some(true)
                || (!group.policy.discoverable
                    && node.props.bool(PropId::AccessibilityDisabled) == Some(true))
            {
                continue;
            }
            if group.policy.discoverable {
                self.entry(candidate, out);
            } else {
                out.push(candidate);
            }
        }
        Ok(())
    }
}

pub type FocusIdentity = (ViewId, u32);

#[derive(Default)]
pub struct FocusHistory {
    root: Option<FocusIdentity>,
    nodes: BTreeMap<FocusIdentity, Past>,
    gaps: BTreeMap<FocusIdentity, FocusGap<FocusIdentity>>,
}

struct Past {
    id: ViewId,
    position: Option<(FocusIdentity, usize)>,
    children: Vec<ViewId>,
}

impl FormerFocusTree for FocusHistory {
    type Key = FocusIdentity;

    fn position(&self, key: FocusIdentity) -> Option<(FocusIdentity, usize)> {
        self.nodes.get(&key)?.position
    }

    fn children(&self, parent: FocusIdentity) -> &[ViewId] {
        &self.nodes[&parent].children
    }
}

impl FocusHistory {
    pub fn publish(&mut self, kernel: &WebDom, root: ViewId) {
        let selected = kernel.node(root).map(|node| (node.id, node.key.generation));
        let mut nodes = BTreeMap::new();
        for id in kernel.preorder_where(&SceneDom::roots(kernel), |_, _| true) {
            let node = kernel.node(id).expect("preorder names a mounted node");
            if node.is_inline_run() {
                continue;
            }
            let position = node.parent.and_then(|p| kernel.node(p)).map(|parent| {
                let slot = if parent.node_type == NodeType::Text {
                    parent
                        .child_nodes()
                        .take_while(|child| child.id != id)
                        .filter(|child| !child.is_inline_run())
                        .count()
                } else {
                    parent.child_ids().iter().position(|&c| c == id).unwrap_or(0)
                };
                ((parent.id, parent.key.generation), slot)
            });
            nodes.insert(
                (id, node.key.generation),
                Past {
                    id,
                    position,
                    children: node
                        .child_nodes()
                        .filter(|child| !child.is_inline_run())
                        .map(|child| child.id)
                        .collect(),
                },
            );
        }
        if selected == self.root {
            let gone: BTreeSet<_> =
                self.nodes.keys().copied().filter(|k| !nodes.contains_key(k)).collect();
            self.gaps = resolve_focus_gaps(
                self,
                &self.gaps,
                gone,
                |k| nodes.contains_key(&k),
                |id, parent| {
                    let node = kernel.node(id)?;
                    let k = (node.id, node.key.generation);
                    let entry = nodes.get(&k)?;
                    (entry.position?.0 == parent).then_some(k)
                },
                |_| {},
            );
        } else {
            self.gaps.clear();
        }
        self.nodes = nodes;
        self.root = selected;
    }

    pub fn gaps(
        &self,
    ) -> impl Iterator<Item = (FocusIdentity, ViewId, Option<ViewId>, usize)> + '_ {
        self.gaps.iter().map(|(&key, gap)| {
            let parent = &self.nodes[&gap.parent];
            let next = gap.successor.map(|anchor| &self.nodes[&anchor]);
            let slot = next
                .and_then(|anchor| anchor.position)
                .map_or(parent.children.len(), |(_, slot)| slot);
            (key, parent.id, next.map(|node| node.id), slot)
        })
    }

    pub fn accepted_focus(&mut self) {
        self.gaps.clear();
    }
}
