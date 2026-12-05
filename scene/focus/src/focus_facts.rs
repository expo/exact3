//! The selected publisher's projection of settled focus inputs (LLP 1177.024).

use crate::{
    wire::{self, group_key, node_flags, policy, Fact, Group, GroupKey, HeldGroup, Owners},
    Key,
};
use exact_scene::dom::{FocusMembers, FocusPolicy, SceneDom, SceneNode};
use exact_scene::{NodeType, PropId, RoleAxis, ROLE_KEYS};
use exact_scene::{Producer, Revision, Snapshot, Table};
use exact_scene_schema::controls::ControlKind;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct FocusFacts {
    stamp: Option<(u64, u64)>,
    #[cfg(debug_assertions)]
    pub(crate) group_work: [usize; 4],
    #[cfg(debug_assertions)]
    pub(crate) group_kernel_calls: usize,
    ranks: BTreeMap<Key, i64>,
    groups: BTreeMap<GroupKey, HeldGroup>,
    owners: Owners,
    flags: BTreeMap<Key, u32>,
    inputs: BTreeMap<Key, Input>,
    radios: BTreeMap<String, BTreeSet<Key>>,
}

pub(crate) struct Change {
    stamp: (u64, u64),
    whole: bool,
    rows: BTreeMap<Key, Row>,
    gone: BTreeSet<Key>,
    pub(crate) bytes: Vec<u8>,
    group_work: GroupWork,
    facts: Vec<Fact>,
    pub(crate) flags: BTreeMap<Key, u32>,
}

#[derive(Default)]
struct GroupWork {
    #[cfg(debug_assertions)]
    counts: [usize; 4],
    #[cfg(debug_assertions)]
    calls: usize,
}

impl GroupWork {
    fn count(&mut self, _at: usize, _count: usize) {
        #[cfg(debug_assertions)]
        {
            self.counts[_at] += _count;
        }
    }

    fn call(&mut self) {
        #[cfg(debug_assertions)]
        {
            self.calls += 1;
        }
    }
}

struct Row {
    rank: i64,
    input: Option<Input>,
    flags: u32,
}

struct Input {
    parent: Option<u32>,
    children: Vec<u32>,
    value: InputValue,
}

#[derive(PartialEq, Eq)]
struct InputValue {
    role: Option<String>,
    semantic: Option<String>,
    control: Option<ControlKind>,
    link: bool,
    focusable: bool,
    selected: bool,
    checked: bool,
    radio_name: Option<String>,
    gates: u32,
    disabled: bool,
}

impl InputValue {
    fn new(node: &SceneNode<'_>, flags: u32) -> Self {
        let props = node.props;
        let control = ControlKind::of(node.node_type, props);
        Self {
            role: props.str(PropId::AccessibilityRole).map(str::to_owned),
            semantic: props.str(PropId::SemanticTag).map(str::to_owned),
            control,
            link: props.str(PropId::Href).is_some(),
            focusable: node.focusable(),
            selected: props.bool(PropId::AccessibilitySelected) == Some(true),
            checked: props.bool(PropId::AccessibilityChecked) == Some(true),
            radio_name: (control == Some(ControlKind::Radio))
                .then(|| props.str(PropId::Name).unwrap_or_default())
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            gates: flags & !node_flags::TAB_STOP,
            disabled: props.bool(PropId::Disabled) == Some(true),
        }
    }
}

fn edited_children<'a>(old: &[u32], new: &'a [u32], work: &mut GroupWork) -> Option<&'a [u32]> {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(a, b)| {
            work.count(1, 1);
            a == b
        })
        .count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| {
            work.count(1, 1);
            a == b
        })
        .count();
    Some(&new[prefix..new.len() - suffix])
}

impl FocusFacts {
    pub(crate) fn collect(
        &self,
        kernel: &dyn SceneDom,
        core: &Producer,
        revision: Option<&Revision>,
    ) -> Result<Change, String> {
        let scene = core.snapshot();
        let stamp = (kernel.incarnation(), kernel.epoch());
        let whole = revision.is_some_and(|r| r.header.whole != 0);
        let commits = self
            .stamp
            .filter(|s| !whole && s.0 == stamp.0)
            .and_then(|s| kernel.receipts_since(s.1));
        let rebuild = commits.is_none();
        let mut changed = BTreeSet::new();
        let mut gone = BTreeSet::new();
        if let Some(commits) = commits {
            for commit in commits {
                changed.extend(
                    commit
                        .created
                        .into_iter()
                        .chain(commit.touched)
                        .chain(commit.renewed)
                        .filter_map(|key| kernel.node_by_key(key).map(|node| node.id)),
                );
            }
        } else {
            changed.extend(scene.all_reading_order());
        }
        let scene_rows: BTreeSet<_> =
            revision.into_iter().flat_map(|r| r.nodes.iter().map(|n| n.node)).collect();
        changed.extend(&scene_rows);
        if let Some(revision) = revision {
            gone.extend(
                revision
                    .removals
                    .iter()
                    .filter(|row| row.table == Table::Node as u32)
                    .map(|row| row.key),
            );
        }
        if rebuild && !whole {
            gone.extend(self.inputs.keys().copied().filter(|key| !held(scene, *key)));
        }
        let mut work = GroupWork::default();
        let mut owners = BTreeSet::new();
        let mut policies = BTreeMap::new();
        let mut branches = BTreeSet::new();
        let mut names = BTreeMap::<String, BTreeSet<Key>>::new();
        let mut rows = BTreeMap::new();
        for id in changed {
            let Some(node) = kernel.node(id) else { continue };
            if !held(scene, key(&node)) {
                if node.is_inline_run() {
                    if let Some(owner) = nearest_descendant_role(kernel, node.parent) {
                        owners.insert(owner);
                    }
                }
                continue;
            };
            let k = key(&node);
            let item = scene.item(id).expect("mounted focus input has a record");
            let tab_index = node.focus_rank();
            let flags = gates(&node, tab_index);
            let rank = tab_index.unwrap_or(0).max(0);
            let prior = (!whole).then(|| self.inputs.get(&k)).flatten();
            let value = InputValue::new(&node, flags);
            let attributes = prior.is_none_or(|old| old.value != value);
            let moved = prior.is_some_and(|old| old.parent != node.parent);
            let edges = match prior {
                None => Some(item.children.as_slice()),
                Some(old) if scene_rows.contains(&id) => {
                    edited_children(&old.children, &item.children, &mut work)
                }
                Some(_) => None,
            };
            if let Some(edges) = edges {
                branches.extend(edges);
            }
            if node.node_type == NodeType::Text {
                if let Some(owner) = nearest_descendant_role(kernel, Some(id)) {
                    owners.insert(owner);
                }
            }
            if moved
                || prior.is_some_and(|old| {
                    (old.value.role != value.role
                        && (old.value.role.as_deref().is_some_and(is_role_owner)
                            || node.focus_policy().is_some()))
                        || (old.value.gates ^ value.gates) & (node_flags::INERT | node_flags::SCOPE)
                            != 0
                        || old.value.control != value.control
                })
            {
                branches.insert(id);
                owners.extend(nearest_descendant_role(kernel, node.parent));
                owners.extend(nearest_descendant_role(kernel, prior.and_then(|old| old.parent)));
            }
            let policy = node.focus_policy();
            if attributes || moved || edges.is_some() || rebuild {
                if let Some(old) = prior {
                    if let Some(name) = &old.value.radio_name {
                        names.entry(name.clone()).or_default();
                    }
                }
                if let Some(name) = &value.radio_name {
                    names.entry(name.clone()).or_default().insert(k);
                }
                if attributes || moved {
                    self.mark_old_owner(k, &mut owners);
                    mark_role_owners(kernel, id, &mut owners);
                }
                if policy.is_some() || self.is_role_owner(k) {
                    owners.insert(k);
                } else if edges.is_some() || moved {
                    if let Some(owner) = nearest_role(kernel, node.parent) {
                        owners.insert(owner);
                    }
                }
            }
            if let Some(group) = self.groups.get(&(k, false)).filter(|_| !whole) {
                if let Some(policy) = policy {
                    let next = encode_policy(policy)
                        | group.policy
                            & (policy::STRUCTURAL
                                | policy::MULTIPLE_PREFERRED
                                | policy::UNPROJECTED);
                    if next != group.policy {
                        policies.insert(k, next);
                    }
                }
            }
            let input = (attributes || moved || edges.is_some() || rebuild).then(|| {
                work.count(2, item.children.len());
                Input { parent: node.parent, children: item.children.clone(), value }
            });
            rows.insert(k, Row { rank, input, flags });
        }
        for &k in &gone {
            self.mark_old_owner(k, &mut owners);
            if let Some(name) = self.inputs.get(&k).and_then(|old| old.value.radio_name.as_ref()) {
                names.entry(name.clone()).or_default();
            }
        }
        if !whole {
            let mut seen = BTreeSet::new();
            while let Some(id) = branches.pop_first() {
                if !seen.insert(id) {
                    continue;
                }
                let Some(node) = kernel.node(id) else { continue };
                let k = key(&node);
                if let Some(name) = node.props.str(PropId::Name).filter(|name| {
                    !name.is_empty()
                        && ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio)
                }) {
                    names.entry(name.to_owned()).or_default().insert(k);
                }
                self.mark_old_owner(k, &mut owners);
                mark_role_owners(kernel, id, &mut owners);
                if node.focus_policy().is_some() {
                    owners.insert(k);
                }
                branches.extend(node.child_nodes().into_iter().map(|node| node.id));
            }
        }

        let mut groups = BTreeMap::new();
        for owner in owners {
            if !held(scene, owner) {
                continue;
            }
            policies.remove(&owner);
            let was_role = !whole && self.is_role_owner(owner);
            if kernel.node(owner as u32).and_then(|node| node.focus_policy()).is_some() {
                work.call();
                let answer = kernel
                    .role_focus_members(owner as u32, &mut || work.count(0, 1))
                    .expect("mounted role owner");
                self.diff(scene, answer, false, whole, &mut groups);
            } else if was_role {
                groups.insert((owner, false), Fact::RemoveComposite((owner, false)));
            }
        }
        for (key, policy) in policies {
            groups.insert(
                (key, false),
                Fact::Composite {
                    key,
                    policy,
                    preferred: self.groups[&(key, false)].preferred,
                    start: 0,
                    removed: 0,
                    insert: vec![],
                },
            );
        }
        self.radio_edits(kernel, scene, names, whole, &mut groups, &mut work);
        let mut facts: Vec<_> = groups.into_values().collect();

        let mut flags = BTreeMap::new();
        for (&key, row) in &rows {
            let old_rank = if whole { 0 } else { self.ranks.get(&key).copied().unwrap_or(0) };
            let old_flags = if whole { 0 } else { self.flags.get(&key).copied().unwrap_or(0) };
            if row.rank != old_rank {
                facts.push(Fact::Rank(key, row.rank));
            }
            if row.flags != old_flags {
                flags.insert(key, row.flags);
            }
        }
        let bytes = wire::encode(&facts)?;
        Ok(Change { stamp, whole, rows, gone, bytes, flags, group_work: work, facts })
    }

    fn is_role_owner(&self, key: Key) -> bool {
        self.groups.contains_key(&(key, false))
    }

    fn mark_old_owner(&self, key: Key, owners: &mut BTreeSet<Key>) {
        owners.extend(
            self.owners
                .of(key)
                .into_iter()
                .flatten()
                .filter_map(|(owner, peer)| (!peer).then_some(owner)),
        );
    }

    fn radio_edits(
        &self,
        kernel: &dyn SceneDom,
        scene: &Snapshot,
        names: BTreeMap<String, BTreeSet<Key>>,
        whole: bool,
        groups: &mut BTreeMap<GroupKey, Fact>,
        work: &mut GroupWork,
    ) {
        let mut before = BTreeSet::new();
        let mut after = BTreeSet::new();
        for (name, mut candidates) in names {
            if let Some(keys) = self.radios.get(&name).filter(|_| !whole) {
                before.extend(
                    keys.iter().copied().filter(|key| self.groups.contains_key(&(*key, true))),
                );
                candidates.extend(keys);
            }
            let mut candidates = candidates
                .into_iter()
                .filter(|&key| held(scene, key))
                .filter_map(|key| kernel.node(key as u32))
                .filter(|node| {
                    ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio)
                        && node.props.str(PropId::Name) == Some(name.as_str())
                })
                .map(|node| node.id)
                .peekable();
            let Some(&first) = candidates.peek() else { continue };
            work.call();
            let mut inspected = candidates.inspect(|_| work.count(0, 1));
            let members = kernel.radio_group_from(first, &mut inspected);
            if let Some(answer) = kernel.radio_focus_members(members) {
                if let Some(item) = scene.item(answer.owner) {
                    after.insert(item.node.key());
                    self.diff(scene, answer, true, whole, groups);
                }
            }
        }
        for &owner in before.difference(&after) {
            if held(scene, owner) {
                groups.insert((owner, true), Fact::RemoveComposite((owner, true)));
            }
        }
    }

    fn diff(
        &self,
        scene: &Snapshot,
        answer: FocusMembers,
        peer: bool,
        whole: bool,
        groups: &mut BTreeMap<GroupKey, Fact>,
    ) {
        let Some(owner) = scene.item(answer.owner).map(|item| item.node.key()) else { return };
        let unprojected = answer.members.iter().any(|&member| scene.item(member).is_none());
        let members = answer
            .members
            .into_iter()
            .filter_map(|member| scene.item(member).map(|item| item.node.key()))
            .collect();
        let mut preferred = answer
            .preferred
            .into_iter()
            .filter_map(|member| scene.item(member).map(|item| item.node.key()));
        let preferred_key = preferred
            .next()
            .or_else(|| answer.authored.and_then(|id| scene.item(id)).map(|item| item.node.key()))
            .unwrap_or(0);
        let policy = encode_policy(answer.policy)
            | bit(unprojected, policy::UNPROJECTED)
            | bit(answer.structural, policy::STRUCTURAL)
            | bit(peer, policy::PEER)
            | bit(preferred.next().is_some(), policy::MULTIPLE_PREFERRED);
        let next = Group { preferred: preferred_key, policy, members };
        let id = (owner, peer);
        let old = (!whole).then(|| self.groups.get(&id)).flatten();
        let members = old.map_or_else(Vec::new, |old| old.members.keys());
        if old.is_none_or(|old| (old.policy, old.preferred) != (next.policy, next.preferred))
            || members != next.members
        {
            let replace = old.is_some_and(|old| (old.policy ^ next.policy) & policy::FALLBACK != 0);
            groups.insert(id, Fact::group(owner, &members, &next, replace));
        }
    }

    fn remove_input(&mut self, key: Key, old: Input) {
        if let Some(name) = old.value.radio_name {
            if let Some(radios) = self.radios.get_mut(&name) {
                radios.remove(&key);
                if radios.is_empty() {
                    self.radios.remove(&name);
                }
            }
        }
    }

    pub(crate) fn accept(&mut self, change: Change) {
        let Change { stamp, whole, rows, gone, mut group_work, facts, .. } = change;
        if whole {
            self.ranks.clear();
            self.groups.clear();
            self.owners = Owners::default();
            self.flags.clear();
            self.inputs.clear();
            self.radios.clear();
        }
        for owner in gone {
            self.ranks.remove(&owner);
            self.flags.remove(&owner);
            if let Some(input) = self.inputs.remove(&owner) {
                self.remove_input(owner, input);
            }
            group_work.count(3, self.remove_group((owner, false)));
            group_work.count(3, self.remove_group((owner, true)));
        }
        for (key, row) in rows {
            set_nonzero(&mut self.ranks, key, row.rank);
            set_nonzero(&mut self.flags, key, row.flags);
            if let Some(input) = row.input {
                let name = input.value.radio_name.clone();
                if let Some(prior) = self.inputs.insert(key, input) {
                    self.remove_input(key, prior);
                }
                if let Some(name) = name {
                    self.radios.entry(name).or_default().insert(key);
                }
            }
        }
        // A move releases the old membership before inserting the new one.
        for fact in &facts {
            match fact {
                Fact::RemoveComposite(owner) => group_work.count(3, self.remove_group(*owner)),
                Fact::Composite { key, policy, start, removed, .. } if *removed > 0 => {
                    let group = self
                        .groups
                        .get_mut(&group_key(*key, *policy))
                        .expect("splice names its group");
                    for slot in (*start..*start + *removed).rev() {
                        let member =
                            group.members.at(slot as u32).expect("splice names its member");
                        group.members.remove(member);
                        self.owners.remove(member, group.policy);
                        group_work.count(3, 1);
                    }
                }
                _ => {}
            }
        }
        for fact in facts {
            if let Fact::Composite { key, policy, preferred, start, insert, .. } = fact {
                let id = group_key(key, policy);
                let group = self.groups.entry(id).or_default();
                for (offset, member) in insert.into_iter().enumerate() {
                    group.members.insert((start + offset) as u32, member);
                    self.owners.insert(member, id, policy);
                    group_work.count(3, 1);
                }
                (group.policy, group.preferred) = (policy, preferred);
            }
        }
        self.stamp = Some(stamp);
        #[cfg(debug_assertions)]
        {
            self.group_work = group_work.counts;
            self.group_kernel_calls = group_work.calls;
        }
    }

    pub(crate) fn flags(&self, change: &Change, key: Key) -> u32 {
        change
            .rows
            .get(&key)
            .map(|row| row.flags)
            .or_else(|| (!change.whole).then(|| self.flags.get(&key).copied()).flatten())
            .unwrap_or(0)
    }

    fn remove_group(&mut self, owner: GroupKey) -> usize {
        let Some(group) = self.groups.remove(&owner) else { return 0 };
        for member in group.members.keys() {
            self.owners.remove(member, group.policy);
        }
        group.members.len() as usize
    }
}

fn is_role_owner(role: &str) -> bool {
    role == "toolbar" || ROLE_KEYS.iter().any(|row| row.role == role)
}

fn mark_role_owners(kernel: &dyn SceneDom, id: u32, owners: &mut BTreeSet<Key>) {
    for owner in [kernel.role_focus_owner(id), kernel.role_focus_fallback(id)].into_iter().flatten()
    {
        if let Some(owner) = kernel.node(owner) {
            owners.insert(key(&owner));
        }
    }
}

fn nearest_descendant_role(kernel: &dyn SceneDom, mut at: Option<u32>) -> Option<Key> {
    while let Some(node) = at.and_then(|id| kernel.node(id)) {
        if ROLE_KEYS.iter().any(|row| {
            row.descendants && node.props.str(PropId::AccessibilityRole) == Some(row.role)
        }) {
            return Some(key(&node));
        }
        at = node.parent;
    }
    None
}

fn nearest_role(kernel: &dyn SceneDom, mut at: Option<u32>) -> Option<Key> {
    while let Some(node) = at.and_then(|id| kernel.node(id)) {
        if node.focus_policy().is_some() {
            return Some(key(&node));
        }
        at = node.parent;
    }
    None
}

fn set_nonzero<T: Default + Eq>(rows: &mut BTreeMap<Key, T>, key: Key, value: T) {
    if value == T::default() {
        rows.remove(&key);
    } else {
        rows.insert(key, value);
    }
}

fn held(scene: &Snapshot, owner: Key) -> bool {
    scene.item(owner as u32).is_some_and(|item| item.node.key() == owner)
}

fn key(node: &SceneNode<'_>) -> Key {
    u64::from(node.id) | (u64::from(node.key.generation) << 32)
}

fn bit(on: bool, flag: u32) -> u32 {
    if on {
        flag
    } else {
        0
    }
}

fn gates(node: &SceneNode<'_>, tab_index: Option<i64>) -> u32 {
    bit(node.focus_preferred(), node_flags::PREFERRED)
        | bit(node.props.contains(PropId::Popover), node_flags::SCOPE)
        | bit(node.focus_hidden(), node_flags::HIDDEN)
        | bit(node.focus_inert(), node_flags::INERT)
        | bit(
            node.props.bool(PropId::AccessibilityDisabled) == Some(true),
            node_flags::ARIA_DISABLED,
        )
        | bit(tab_index.is_some_and(|tab| tab < 0), node_flags::NEGATIVE)
        | bit(
            tab_index.is_some_and(|tab| tab >= 0)
                && node.props.bool(PropId::Focusable) != Some(false),
            node_flags::TAB_STOP,
        )
}

fn encode_policy(policy: FocusPolicy) -> u32 {
    let axis = match policy.axis {
        RoleAxis::Horizontal => 0,
        RoleAxis::Vertical => policy::VERTICAL,
        RoleAxis::Both => policy::BOTH,
    };
    axis | bit(policy.wraps, policy::WRAP)
        | bit(policy.ends, policy::ENDS)
        | bit(policy.press, policy::ACTIVATE)
        | bit(policy.discoverable, policy::DISCOVERABLE)
        | bit(policy.fallback, policy::FALLBACK)
        | bit(policy.container, policy::CONTAINER)
}

#[cfg(test)]
#[path = "focus_facts_tests.rs"]
mod tests;
