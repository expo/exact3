//! Apply the selected extension and the base revision as one publication.

use crate::{
    entries::{Binding, Entries},
    rank::{Path, Ranks, Work},
    wire::{self, group_key, node_flags, policy, Fact, GroupKey, HeldGroup, Owners},
    Child, Key, Node, Position, Publication, Scope, Snapshot,
};
use exact_scene::dom::{resolve_focus_gaps, FocusGap, FormerFocusTree};
use exact_scene::ROLE_KEYS;
use exact_scene::{flag, Header, Item, Kind, Revision, Role, Table};
use std::collections::{BTreeMap, BTreeSet};

const LOCAL_GATE: u32 =
    flag::DISABLED | flag::FOCUSABLE | node_flags::TAB_STOP | node_flags::HIDDEN;

#[derive(Default)]
pub struct Applied {
    scene: exact_scene::Snapshot,
    roots: Vec<Key>,
    entries: Entries,
    positions: BTreeMap<Key, Position>,
    gaps: BTreeMap<Key, FocusGap<Key>>,
    ranks: Ranks,
    groups: BTreeMap<GroupKey, HeldGroup>,
    members: Owners,
    #[cfg(debug_assertions)]
    rank_work: [usize; 4],
    #[cfg(debug_assertions)]
    scope_gate_work: std::cell::Cell<[usize; 3]>,
    #[cfg(debug_assertions)]
    publication_work: [usize; 4],
    #[cfg(debug_assertions)]
    member_work: [usize; 3],
}

#[derive(Default)]
struct Patch {
    gone: BTreeSet<Key>,
    ranks: BTreeMap<Key, i64>,
    groups: BTreeMap<GroupKey, Option<Edit>>,
    positions: BTreeMap<Key, Position>,
    gaps: BTreeMap<Key, FocusGap<Key>>,
    gap_work: GapWork,
    member_work: MemberWork,
    entries: BTreeMap<u64, Option<Binding>>,
    local_gates: BTreeSet<Key>,
    branches: BTreeSet<Key>,
}

struct Edit {
    policy: u32,
    preferred: Key,
    start: usize,
    end: usize,
    insert: Vec<Key>,
}

impl Edit {
    fn removes(&self, at: Position) -> bool {
        (self.start..self.end).contains(&(at.slot as usize))
    }
}

impl Applied {
    /// Apply both channels or keep the previous applied revision.
    pub fn apply(&mut self, publication: &Publication) -> Result<(), String> {
        let revision = &publication.scene;
        let whole = revision.header.whole != 0;
        self.check_header(&revision.header)?;
        if publication.focus_extent != publication.focus.len() {
            let reason = match (publication.focus_extent, publication.focus.len()) {
                (_, 0) => "missing focus extension",
                (0, _) => "unexpected focus extension",
                _ => "focus extension differs from the declared extent",
            };
            return Err(format!("{reason}; republish the whole revision"));
        }
        let mut patch = self.prepare(revision, &publication.focus)?;
        let previous_scope = self.active_root();
        let mut work = Work::default();
        let mut affected: BTreeSet<_> = patch
            .ranks
            .keys()
            .chain(patch.gone.iter())
            .chain(&patch.local_gates)
            .copied()
            .collect();
        if !whole {
            let paths: BTreeSet<_> = patch
                .branches
                .iter()
                .chain(patch.positions.keys())
                .filter_map(|&key| self.path(key, &mut work))
                .collect();
            let mut previous: Option<Path> = None;
            for path in paths {
                if previous.as_ref().is_some_and(|parent| path.is_within(parent)) {
                    continue;
                }
                self.ranks.affected(&path, &mut affected, &mut work);
                previous = Some(path);
            }
        }
        let h = revision.header;
        let focus_only = !whole
            && h.tables == 0
            && revision.children.len() == h.roots as usize
            && revision.size() == size_of::<Header>() + size_of::<u32>() * revision.children.len()
            && revision.children.iter().copied().eq(self.roots.iter().map(|&root| root as u32));
        if focus_only {
            self.scene.header = h;
        } else {
            self.scene.apply(revision)?;
        }
        #[cfg(debug_assertions)]
        {
            let [ancestry, siblings] = patch.gap_work.counts;
            self.publication_work = [0, usize::from(!focus_only), ancestry, siblings];
            self.member_work = patch.member_work.counts;
        }
        if whole {
            self.ranks = Ranks::default();
            self.groups.clear();
            self.members = Owners::default();
            self.positions.clear();
            self.roots.clear();
            self.entries = Entries::default();
        }
        for key in patch.gone {
            self.positions.remove(&key);
        }
        self.positions.extend(patch.positions);
        for &root in &revision.children[..revision.header.roots as usize] {
            let key = self.node_key(root).expect("the applied root has a record");
            self.positions.remove(&key);
        }
        let rank_only = focus_only && patch.groups.is_empty();
        self.install_groups(patch.groups);
        self.entries.apply(patch.entries);
        self.roots = revision.children[..revision.header.roots as usize]
            .iter()
            .filter_map(|&root| self.node_key(root))
            .collect();
        if self.active_root() == previous_scope {
            self.gaps = patch.gaps;
        } else {
            self.gaps.clear();
        }
        work.receipts(
            patch.ranks.len()
                + revision.nodes.len()
                + revision.removals.len()
                + revision.entries.len(),
        );
        let changed: Vec<_> = affected
            .into_iter()
            .filter_map(|key| {
                if rank_only {
                    if let Some(&rank) = patch.ranks.get(&key) {
                        if self.ranks.change_value(key, rank, &mut work) {
                            return None;
                        }
                    }
                }
                let old = self.ranks.remove(key, &mut work);
                let rank = patch.ranks.remove(&key).unwrap_or(old);
                (rank > 0).then_some((key, rank))
            })
            .collect();
        for (key, rank) in changed {
            if let Some(path) = self.path(key, &mut work) {
                let scope = self.rank_scope(key, &mut work);
                self.ranks.insert(key, rank, path, scope, &mut work);
            }
        }
        #[cfg(debug_assertions)]
        {
            self.rank_work = work.counts;
        }
        Ok(())
    }

    fn check_header(&self, header: &Header) -> Result<(), String> {
        let held = self.scene.header;
        let whole = header.whole != 0;
        if header.schema != exact_scene::SCHEMA {
            return Err(format!(
                "scene schema {} is unsupported; rebuild the focus reader",
                header.schema
            ));
        }
        if held.revision != 0
            && (header.session, header.generation) != (held.session, held.generation)
        {
            return Err("another session or generation's revision; restart this consumer".into());
        }
        if (!whole && (held.revision == 0 || header.base != held.revision))
            || header.revision <= held.revision
        {
            return Err(format!(
                "revision {} on base {} does not follow the held {}; republish the whole revision",
                header.revision, header.base, held.revision
            ));
        }
        Ok(())
    }

    fn prepare(&self, revision: &Revision, focus: &[u8]) -> Result<Patch, String> {
        let whole = revision.header.whole != 0;
        let refuse =
            |reason: &str| format!("focus projection {reason}; republish the whole revision");
        let mut patch = Patch::default();
        if !whole {
            patch.gone.extend(
                revision
                    .removals
                    .iter()
                    .filter(|row| row.table == Table::Node as u32)
                    .map(|row| row.key),
            );
        }
        let upserts: BTreeMap<_, _> = revision.nodes.iter().map(|node| (node.node, node)).collect();
        let after = |id: u32| {
            upserts.get(&id).map(|node| node.key()).or_else(|| {
                (!whole)
                    .then(|| self.node_key(id))
                    .flatten()
                    .filter(|key| !patch.gone.contains(key))
            })
        };
        let exists = |key: Key| after(key as u32) == Some(key);
        let (entries, branches) = self.entries.prepare(revision, &patch.gone, after);
        patch.entries = entries;
        patch.branches = branches;
        #[cfg(exact_native)]
        if !whole {
            for row in revision.removals.iter().filter(|row| row.table == Table::Covered as u32) {
                let id = row.key as u32;
                if self.covered(id) {
                    if let Some(key) = after(id) {
                        patch.branches.insert(key);
                    }
                }
            }
            for row in &revision.covered {
                if (row.whole != 0) != self.covered(row.node) {
                    if let Some(key) = after(row.node) {
                        patch.branches.insert(key);
                    }
                }
            }
        }
        let roots = revision
            .children
            .get(..revision.header.roots as usize)
            .ok_or_else(|| refuse("has a truncated root list"))?;
        let mut changed_children = BTreeMap::new();
        for &root in roots {
            if let Some(key) = after(root) {
                if !whole && self.positions.contains_key(&key) {
                    patch.branches.insert(key);
                }
            }
        }

        for node in &revision.nodes {
            let key = node.key();
            let old = (!whole).then(|| self.item(key)).flatten();
            if let Some(previous) = (!whole)
                .then(|| self.node_key(node.node))
                .flatten()
                .filter(|&previous| previous != key)
            {
                if let Some(position) = self.positions.get(&previous) {
                    if exists(position.parent) {
                        patch.positions.entry(key).or_insert(*position);
                    }
                }
            }
            let offset = node.children_offset as usize;
            let end = offset
                .checked_add(node.children_count as usize)
                .ok_or_else(|| refuse("has an overflowing child extent"))?;
            let children = revision
                .children
                .get(offset..end)
                .ok_or_else(|| refuse("has a truncated child list"))?;
            if old.is_none_or(|old| old.children != children) {
                if !whole && !self.groups.is_empty() && (old.is_some() || !children.is_empty()) {
                    changed_children.insert(
                        key,
                        (old.map_or(&[][..], |old| old.children.as_slice()), children),
                    );
                }
                for (slot, &child) in children.iter().enumerate() {
                    if let Some(child) = after(child) {
                        let position = Position { parent: key, slot: slot as u32 };
                        if whole || self.positions.get(&child) != Some(&position) {
                            patch.positions.insert(child, position);
                        }
                    }
                }
            }
            let previous = old.map_or(0, |item| item.node.flags);
            if (previous ^ node.flags) & LOCAL_GATE != 0 {
                patch.local_gates.insert(key);
            }
            if (previous ^ node.flags) & (node_flags::INERT | node_flags::SCOPE) != 0 {
                patch.branches.insert(key);
            }
        }
        for fact in wire::decode(focus)? {
            match fact {
                Fact::Rank(key, rank) => {
                    if !exists(key)
                        || (rank == 0 && (whole || self.ranks.value(key) == 0))
                        || patch.ranks.insert(key, rank).is_some()
                    {
                        return Err(refuse("has a rank row for an invalid or duplicate owner"));
                    }
                }
                Fact::RemoveComposite(id) => {
                    if whole
                        || !exists(id.0)
                        || !self.groups.contains_key(&id)
                        || patch.groups.insert(id, None).is_some()
                    {
                        return Err(refuse("removes a composite that is absent or duplicated"));
                    }
                    patch.branches.insert(id.0);
                }
                Fact::Composite { key, policy, preferred, start, removed, insert } => {
                    let id = group_key(key, policy);
                    let old = (!whole).then(|| self.groups.get(&id)).flatten();
                    let len = old.map_or(0, |group| group.members.len() as usize);
                    let end = start
                        .checked_add(removed)
                        .filter(|&end| end <= len)
                        .ok_or_else(|| refuse("splices outside a composite order"))?;
                    let edit = Edit { policy, preferred, start, end, insert };
                    if !exists(key) || patch.groups.insert(id, Some(edit)).is_some() {
                        return Err(refuse(
                            "has a composite row for an invalid or duplicate owner",
                        ));
                    }
                    if old.is_none() {
                        patch.branches.insert(key);
                    }
                }
            }
        }
        for &owner in &patch.gone {
            for id in [(owner, false), (owner, true)] {
                if self.groups.contains_key(&id) {
                    patch.groups.entry(id).or_insert(None);
                }
            }
        }
        let replaces = |key: Key, id: GroupKey| {
            patch.gone.contains(&id.0)
                || patch.groups.get(&id).is_some_and(|edit| {
                    edit.as_ref().is_none_or(|edit| {
                        self.groups
                            .get(&id)
                            .and_then(|group| group.members.position(key))
                            .is_some_and(|slot| edit.removes(Position { parent: id.0, slot }))
                    })
                })
        };
        for key in &patch.gone {
            if self.members.of(*key).into_iter().flatten().any(|owner| !replaces(*key, owner)) {
                return Err(refuse("keeps a removed composite member in its order"));
            }
        }
        let position = |key: Key| {
            if roots.contains(&(key as u32)) {
                return None;
            }
            let position = patch
                .positions
                .get(&key)
                .or_else(|| (!whole).then(|| self.positions.get(&key)).flatten())
                .copied()
                .filter(|position| exists(position.parent))?;
            let child = if let Some(parent) = upserts.get(&(position.parent as u32)) {
                (position.slot < parent.children_count)
                    .then(|| {
                        revision
                            .children
                            .get(parent.children_offset as usize + position.slot as usize)
                    })
                    .flatten()
            } else {
                self.item(position.parent)?.children.get(position.slot as usize)
            };
            (child == Some(&(key as u32))).then_some(position)
        };
        let path = |mut key| {
            let mut order = vec![];
            let mut seen = BTreeSet::new();
            while let Some(at) = position(key) {
                if !seen.insert(key) {
                    return None;
                }
                order.push(at.slot as usize);
                key = at.parent;
            }
            order.push(roots.iter().position(|&id| id == key as u32)?);
            order.reverse();
            Some(order)
        };
        let parent = |key| position(key).map(|p| p.parent);
        let descendant = |member: Key, owner: Key| {
            let mut pending = parent(member);
            let mut seen = BTreeSet::new();
            while let Some(key) = pending {
                if key == owner {
                    return true;
                }
                if !seen.insert(key) {
                    return false;
                }
                pending = parent(key);
            }
            false
        };
        if !whole {
            let mut moved: Vec<_> = patch
                .positions
                .keys()
                .copied()
                .chain(roots.iter().filter_map(|&id| after(id)))
                .filter(|key| self.positions.get(key).map(|pos| pos.parent) != parent(*key))
                .collect();
            let mut seen = BTreeSet::new();
            while let Some(key) = moved.pop() {
                if !seen.insert(key) {
                    continue;
                }
                for owner in self.members.of(key).into_iter().flatten() {
                    if !owner.1 && !replaces(key, owner) && !descendant(key, owner.0) {
                        return Err(refuse("moves a composite member without editing its order"));
                    }
                }
                if let Some(item) = self.item(key) {
                    moved.extend(item.children.iter().filter_map(|&id| self.node_key(id)));
                }
            }
        }
        let radio = |key: Key| {
            upserts
                .get(&(key as u32))
                .map(|node| node.kind)
                .or_else(|| self.item(key).map(|item| item.node.kind))
                .and_then(Kind::of)
                == Some(Kind::Radio)
        };
        for node in &revision.nodes {
            let key = node.key();
            if let Some(owner) = self.members.primary(key).filter(|_| !whole) {
                if owner.1 && !replaces(key, owner) && !radio(key) {
                    return Err(refuse("keeps a non-radio in a radio peer order"));
                }
            }
        }
        let roles: BTreeMap<_, _> = revision
            .removals
            .iter()
            .filter(|row| row.table == Table::Authored as u32)
            .map(|row| (row.key as u32, None))
            .chain(revision.roles.iter().map(|row| (row.node, Role::of(row.role))))
            .collect();
        let record = |key: Key| {
            upserts.get(&(key as u32)).copied().or_else(|| self.item(key).map(|item| &item.node))
        };
        let authored_role = |key: Key| {
            roles.get(&(key as u32)).copied().unwrap_or_else(|| {
                (!whole && self.item(key).is_some())
                    .then(|| self.scene.row::<exact_scene::Authored>(key as u32))
                    .flatten()
                    .and_then(|(row, _)| Role::of(row.role))
            })
        };
        let menu = |owner: Key| authored_role(owner) == Some(Role::Menu);
        if !whole {
            for &id in roles.keys() {
                if let Some(owner) = after(id) {
                    if self
                        .groups
                        .get(&(owner, false))
                        .is_some_and(|group| group.policy & policy::FALLBACK != 0)
                        && !patch.groups.contains_key(&(owner, false))
                        && !menu(owner)
                    {
                        return Err(refuse("keeps a menu key order on a non-menu owner"));
                    }
                }
            }
        }
        let mut added = BTreeMap::new();
        for (&id, edit) in &patch.groups {
            let Some(edit) = edit else { continue };
            let (owner, peer) = id;
            let valid = |member| {
                exists(member) && if peer { radio(member) } else { descendant(member, owner) }
            };
            if peer && !radio(owner) {
                return Err(refuse("has a non-radio owner for a radio peer order"));
            }
            if edit.policy & policy::FALLBACK != 0 && !menu(owner) {
                return Err(refuse("has a menu key order for a non-menu owner"));
            }
            let owner_slot = Owners::slot(edit.policy);
            if let Some(old) = self.groups.get(&id).filter(|_| !whole) {
                if Owners::slot(old.policy) != owner_slot
                    && (edit.start != 0 || edit.end != old.members.len() as usize)
                {
                    return Err(refuse("changes membership class without replacing its order"));
                }
            }
            for &member in &edit.insert {
                let held = self.members.of(member)[owner_slot].filter(|_| !whole);
                if !valid(member)
                    || added.insert((member, owner_slot), id).is_some()
                    || held.is_some_and(|owner| !replaces(member, owner))
                {
                    return Err(refuse("has an invalid or duplicate composite member"));
                }
            }
            if !edit.insert.is_empty() || edit.start != edit.end {
                let old = self.groups.get(&id).filter(|_| !whole);
                let before =
                    edit.start.checked_sub(1).and_then(|slot| old?.members.at(slot as u32));
                let after = old.and_then(|group| group.members.at(edit.end as u32));
                let mut previous = None;
                for member in before.into_iter().chain(edit.insert.iter().copied()).chain(after) {
                    let next = path(member)
                        .ok_or_else(|| refuse("has a member outside base scene order"))?;
                    if previous.is_some_and(|previous| previous >= next) {
                        return Err(refuse("inserts members out of base scene order"));
                    }
                    previous = Some(next);
                }
            }
            let includes = |member| {
                edit.insert.contains(&member)
                    || (!whole
                        && self.members.of(member)[owner_slot] == Some(id)
                        && !replaces(member, id)
                        && exists(member))
            };
            if peer && !includes(owner) {
                return Err(refuse("omits the owner from its radio peer order"));
            }
            if edit.preferred != 0 && !includes(edit.preferred) {
                return Err(refuse("prefers a key outside its composite order"));
            }
        }
        let mut affected_groups = BTreeSet::new();
        for (&owner, &(before, children)) in &changed_children {
            if self.groups.contains_key(&(owner, false)) {
                affected_groups.insert((owner, false));
            }
            // A child that leaves this list may still belong to a held focus order.
            for key in before
                .iter()
                .map(|&id| self.node_key(id))
                .chain(children.iter().map(|&id| after(id)))
            {
                patch.member_work.count(0);
                if let Some(key) = key {
                    affected_groups.extend(self.members.of(key).into_iter().flatten());
                }
            }
        }
        for id in affected_groups {
            let (owner, peer) = id;
            let old = &self.groups[&id];
            let (start, end, insert) = match patch.groups.get(&id) {
                Some(None) => (0, old.members.len() as usize, &[][..]),
                Some(Some(edit)) => (edit.start, edit.end, edit.insert.as_slice()),
                None => (0, 0, &[][..]),
            };
            let members =
                (0..start)
                    .map(|slot| old.members.at(slot as u32).expect("retained composite prefix"))
                    .chain(insert.iter().copied())
                    .chain((end..old.members.len() as usize).map(|slot| {
                        old.members.at(slot as u32).expect("retained composite suffix")
                    }));
            let mut seen = BTreeSet::new();
            let mut previous = None;
            for member in members {
                patch.member_work.count(1);
                if !peer && !descendant(member, owner) {
                    return Err(refuse("leaves a composite member outside its owner"));
                }
                let next =
                    path(member).ok_or_else(|| refuse("has a member outside base scene order"))?;
                if previous.is_some_and(|previous| previous >= next) {
                    return Err(refuse("leaves members out of base scene order"));
                }
                previous = Some(next);
                seen.insert(member);
            }
            let Some(&(_, children)) = changed_children.get(&owner).filter(|_| !peer) else {
                continue;
            };
            let Some(role) = authored_role(owner) else { continue };
            let toolbar = role == Role::Toolbar;
            let row = ROLE_KEYS.iter().find(|row| row.role == role.name());
            if !toolbar && row.is_none() {
                continue;
            }
            for &child in children {
                patch.member_work.count(2);
                let Some(child) = after(child) else { continue };
                let Some(node) = record(child) else { continue };
                if radio(child)
                    || node.flags & (flag::FOCUSABLE | node_flags::TAB_STOP) == 0
                    || node.flags
                        & (flag::DISABLED
                            | node_flags::ARIA_DISABLED
                            | node_flags::HIDDEN
                            | node_flags::INERT)
                        != 0
                {
                    continue;
                }
                let child_role = authored_role(child);
                let member_role = child_role.map(Role::name).unwrap_or("");
                let required = if let Some(row) = row {
                    let nested = row.descendants
                        && ROLE_KEYS.iter().any(|row| row.descendants && row.role == member_role);
                    !nested
                        && (row.member_roles.iter().any(|member| {
                            member.strip_suffix('*').map_or(member_role == *member, |prefix| {
                                member_role.starts_with(prefix)
                            })
                        }) || (row.member_tags.contains(&"button")
                            && Kind::of(node.kind) == Some(Kind::Button)))
                } else {
                    let primary = added.get(&(child, 0)).copied().or_else(|| {
                        self.members.of(child)[0].filter(|&owner| !replaces(child, owner))
                    });
                    node.flags & flag::FOCUSABLE != 0 && primary.is_none_or(|primary| primary == id)
                };
                if required && !seen.contains(&child) {
                    return Err(refuse("omits an eligible scene child from its composite order"));
                }
            }
        }
        for (&id, edit) in &patch.groups {
            if let Some(group) = self.groups.get(&id).filter(|_| !whole) {
                let range = removal_range(group, edit.as_ref());
                patch.branches.extend(range.filter_map(|slot| group.members.at(slot)));
            }
            if let Some(edit) = edit {
                patch.branches.extend(&edit.insert);
            }
        }
        let successor = |id, parent| {
            let key = after(id)?;
            position(key).filter(|pos| pos.parent == parent)?;
            Some(key)
        };
        let gone = if whole {
            self.positions.keys().copied().filter(|&key| !exists(key)).collect()
        } else {
            patch.gone.clone()
        };
        let mut work = GapWork::default();
        patch.gaps = resolve_focus_gaps(self, &self.gaps, gone, exists, successor, |ancestry| {
            if ancestry {
                work.ancestry()
            } else {
                work.sibling()
            }
        });
        patch.gap_work = work;
        Ok(patch)
    }

    fn install_groups(&mut self, edits: BTreeMap<GroupKey, Option<Edit>>) {
        for (&owner, edit) in &edits {
            if let Some(group) = self.groups.get_mut(&owner) {
                let range = removal_range(group, edit.as_ref());
                for slot in range.rev() {
                    let member = group.members.at(slot).expect("validated member removal");
                    group.members.remove(member);
                    self.members.remove(member, group.policy);
                    #[cfg(debug_assertions)]
                    {
                        self.publication_work[0] += 1;
                    }
                }
            }
        }
        for (owner, edit) in edits {
            let Some(Edit { policy, preferred, start, insert, .. }) = edit else {
                self.groups.remove(&owner);
                continue;
            };
            let group = self.groups.entry(owner).or_default();
            (group.preferred, group.policy) = (preferred, policy);
            for (offset, member) in insert.into_iter().enumerate() {
                group.members.insert((start + offset) as u32, member);
                self.members.insert(member, owner, policy);
                #[cfg(debug_assertions)]
                {
                    self.publication_work[0] += 1;
                }
            }
        }
    }

    fn node_key(&self, id: u32) -> Option<Key> {
        Some(self.scene.item(id)?.node.key())
    }

    fn item(&self, key: Key) -> Option<&Item> {
        self.scene.item(key as u32).filter(|item| item.node.key() == key)
    }

    fn path(&self, mut key: Key, work: &mut Work) -> Option<Path> {
        self.item(key)?;
        let mut edges = Vec::new();
        while let Some(position) = self.positions.get(&key) {
            work.edge();
            edges.push(position.slot);
            key = position.parent;
        }
        edges.reverse();
        Some(Path { root: key, edges })
    }

    fn group(&self, key: Key) -> Option<&HeldGroup> {
        self.groups.get(&(key, true)).or_else(|| self.groups.get(&(key, false)))
    }

    fn role_group(&self, key: Key) -> Option<&HeldGroup> {
        self.groups.get(&(key, false))
    }

    fn rank_scope(&self, mut key: Key, work: &mut Work) -> Option<Key> {
        let record = self.item(key)?.node;
        let flags = record.flags;
        if self.group(key).is_none()
            && flags & node_flags::SCOPE == 0
            && (flags & (node_flags::HIDDEN | flag::DISABLED) != 0
                || flags & (node_flags::TAB_STOP | flag::FOCUSABLE) == 0)
        {
            return None;
        }
        let origin = key;
        let mut nested = None;
        loop {
            let flags = self.item(key)?.node.flags;
            if flags & node_flags::INERT != 0
                || self.covered(key as u32)
                || self.members.primary(key).is_some_and(|owner| owner.0 != key)
            {
                return None;
            }
            if key != origin && flags & node_flags::SCOPE != 0 {
                nested.get_or_insert(key);
            }
            if self.entries.has(key) {
                return Some(nested.unwrap_or(key));
            }
            let Some(position) = self.positions.get(&key) else {
                return Some(nested.unwrap_or(key));
            };
            work.edge();
            key = position.parent;
        }
    }

    fn active_root(&self) -> Option<Key> {
        self.entries.scope().unwrap_or_else(|| self.roots.first().copied())
    }

    #[cfg(debug_assertions)]
    pub fn scope_gate_reads(&self) -> usize {
        self.scope_gate_work.get()[0]
    }

    fn covered(&self, node: u32) -> bool {
        #[cfg(exact_native)]
        {
            self.scene.row::<exact_scene::Covered>(node).is_some_and(|(row, _)| row.whole != 0)
        }
        #[cfg(not(exact_native))]
        {
            let _ = node;
            false
        }
    }

    fn scope_inert(&self, node: u32) -> bool {
        if !self.scene.has_authored_inert() && !self.scene.has_covered() {
            return false;
        }
        #[cfg(debug_assertions)]
        return self.scene.counted_inert(node, &self.scope_gate_work);
        #[cfg(not(debug_assertions))]
        self.scene.inert(node)
    }

    /// Supersede any former position after a keyboard landing commits.
    pub fn accepted_focus(&mut self) {
        self.gaps.clear();
    }

    /// Whether an accepted arrow move also activates its member.
    pub fn activates_on_arrow(&self, group: Key) -> bool {
        self.group(group).is_some_and(|group| group.policy & policy::ACTIVATE != 0)
    }

    #[cfg(debug_assertions)]
    pub fn publication_work(&self) -> [usize; 4] {
        self.publication_work
    }

    #[cfg(debug_assertions)]
    pub fn member_work(&self) -> [usize; 3] {
        self.member_work
    }

    #[cfg(debug_assertions)]
    pub fn rank_work(&self) -> [usize; 4] {
        self.rank_work
    }
}

impl FormerFocusTree for Applied {
    type Key = Key;

    fn position(&self, key: Key) -> Option<(Key, usize)> {
        self.positions.get(&key).map(|position| (position.parent, position.slot as usize))
    }

    fn children(&self, parent: Key) -> &[u32] {
        &self.item(parent).expect("former parent has a record").children
    }
}

impl Snapshot for Applied {
    fn scope(&self) -> Option<Scope> {
        let root = self.active_root()?;
        if self.scope_inert(root as u32) {
            return None;
        }
        Some(Scope { root, ranks: self.ranks.count(root) })
    }

    fn node(&self, key: Key) -> Option<Node> {
        let item = self.item(key)?;
        let flags = item.node.flags;
        let rank = self.ranks.value(key);
        let tab_index = if flags & node_flags::NEGATIVE != 0 { -1 } else { rank };
        let peer = self.groups.get(&(key, true));
        let group = peer.or_else(|| self.role_group(key));
        let compose = |group: &HeldGroup| group.compose(group.members.position(group.preferred));
        let composite = group.map(compose);
        let [exclusive, fallback] = self.members.of(key);
        let member_of = exclusive.or(fallback);
        let peer_group = member_of.filter(|id| id.1).map(|id| id.0);
        Some(Node {
            position: self.positions.get(&key).copied(),
            member_of: member_of.map(|id| id.0).filter(|&owner| owner != key),
            fallback_member_of: exclusive.and(fallback).map(|id| id.0),
            peer_group,
            multiple_preferred: group
                .is_some_and(|group| group.policy & policy::MULTIPLE_PREFERRED != 0),
            preferred: flags & node_flags::PREFERRED != 0,
            structural_children: group.is_some_and(|group| group.policy & policy::STRUCTURAL != 0),
            role_composite: peer.and_then(|_| self.role_group(key)).map(compose),
            children: item.children.len() as u32,
            focusable: flags & (flag::FOCUSABLE | node_flags::TAB_STOP) != 0,
            editable: flags & flag::EDITABLE != 0,
            disabled: flags & flag::DISABLED != 0,
            aria_disabled: flags & node_flags::ARIA_DISABLED != 0,
            hidden: flags & node_flags::HIDDEN != 0,
            inert: flags & node_flags::INERT != 0 || self.covered(key as u32),
            boundary: self.entries.has(key),
            tab_index,
            nested_ranks: (flags & node_flags::SCOPE != 0).then(|| self.ranks.count(key)),
            composite,
        })
    }

    fn child(&self, position: Position) -> Option<Child> {
        let child = *self.item(position.parent)?.children.get(position.slot as usize)?;
        Some(Child::Mounted(self.node_key(child)?))
    }

    fn ranked(&self, scope: Scope, slot: u32) -> Option<Key> {
        self.ranks.at(scope, slot)
    }

    fn rank_position(&self, scope: Scope, key: Key) -> Option<u32> {
        self.ranks.position(scope, key)
    }

    fn member(&self, group: Key, slot: u32) -> Option<Key> {
        self.group(group)?.members.at(slot)
    }

    fn member_position(&self, group: Key, key: Key) -> Option<u32> {
        self.group(group)?.members.position(key)
    }

    fn role_member(&self, group: Key, slot: u32) -> Option<Key> {
        self.role_group(group)?.members.at(slot)
    }

    fn role_member_position(&self, group: Key, key: Key) -> Option<u32> {
        self.role_group(group)?.members.position(key)
    }

    fn removed_position(&self, key: Key) -> Option<Position> {
        let gap = self.gaps.get(&key)?;
        let slot = if let Some(anchor) = gap.successor {
            self.positions.get(&anchor)?.slot
        } else {
            self.item(gap.parent)?.children.len() as u32
        };
        Some(Position { parent: gap.parent, slot })
    }
}

fn removal_range(group: &HeldGroup, edit: Option<&Edit>) -> std::ops::Range<u32> {
    edit.map_or(0..group.members.len(), |edit| edit.start as u32..edit.end as u32)
}

#[derive(Default)]
struct GapWork {
    #[cfg(debug_assertions)]
    counts: [usize; 2],
}

#[derive(Default)]
struct MemberWork {
    #[cfg(debug_assertions)]
    counts: [usize; 3],
}

impl MemberWork {
    fn count(&mut self, _kind: usize) {
        #[cfg(debug_assertions)]
        {
            self.counts[_kind] += 1;
        }
    }
}

impl GapWork {
    fn ancestry(&mut self) {
        #[cfg(debug_assertions)]
        {
            self.counts[0] += 1;
        }
    }

    fn sibling(&mut self) {
        #[cfg(debug_assertions)]
        {
            self.counts[1] += 1;
        }
    }
}
