//! Lexical state of a keyed arm. A render constructs the next set of live
//! frames alongside the scene. Discarding it also discards its local writes.
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

pub type LocalWrites<V> = BTreeMap<String, BTreeMap<u32, V>>;

#[derive(Clone)]
pub struct Context<V>(Option<Rc<Frame<V>>>);
struct Frame<V> {
    region: Option<u32>,
    outer: Context<V>,
    address: String,
    value: Option<V>,
    index: Option<usize>,
    locals: BTreeMap<u32, V>,
}
impl<V> Default for Context<V> {
    fn default() -> Self {
        Self(None)
    }
}
impl<V> Context<V> {
    /// Number of frames between this occurrence and the requested lexical owner.
    pub fn cut(&self, region: Option<u32>) -> Option<u16> {
        let mut frame = self.0.as_deref();
        let mut depth = 0u16;
        while let Some(f) = frame {
            if region.is_some() && region == f.region {
                return Some(depth);
            }
            depth = depth.checked_add(1)?;
            frame = f.outer.0.as_deref();
        }
        region.is_none().then_some(depth)
    }
    pub fn owner_slot(&self, id: u32) -> Option<(&str, &V)> {
        let mut frame = self.0.as_deref();
        while let Some(f) = frame {
            if let Some(v) = f.locals.get(&id) {
                return Some((&f.address, v));
            }
            frame = f.outer.0.as_deref();
        }
        None
    }
    pub fn stage(
        &self,
        changes: &mut LocalWrites<V>,
        slot: u32,
        value: V,
        equal: impl FnOnce(&V, &V) -> bool,
    ) -> Result<(), crate::CoreFault> {
        let (address, old) = self.owner_slot(slot).ok_or(crate::CoreFault::StaleScope)?;
        if !equal(old, &value) {
            changes
                .entry(address.into())
                .or_default()
                .insert(slot, value);
        }
        Ok(())
    }
    fn frame(&self, depth: u16) -> Option<&Frame<V>> {
        let mut frame = self.0.as_deref()?;
        for _ in 0..depth {
            frame = frame.outer.0.as_deref()?;
        }
        Some(frame)
    }
    pub fn item(&self, depth: u16) -> Option<(&V, usize)> {
        let frame = self.frame(depth)?;
        Some((frame.value.as_ref()?, frame.index?))
    }
    pub fn bound(&self, depth: u16) -> Option<&V> {
        let frame = self.frame(depth)?;
        frame.value.as_ref().filter(|_| frame.index.is_none())
    }
}

#[inline]
fn slot_index(id: crate::SlotId, mask: usize) -> usize {
    let h = id.bits().wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((h ^ (h >> 32)) as usize) & mask
}

/// Compact open-addressing map keyed by [`crate::SlotId`], using backward-shift deletion.
pub(super) struct SlotMap<T> {
    entries: Vec<Option<(crate::SlotId, T)>>,
    len: usize,
}
impl<T> Default for SlotMap<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            len: 0,
        }
    }
}
impl<T> SlotMap<T> {
    pub(super) fn get(&self, id: &crate::SlotId) -> Option<&T> {
        if self.len == 0 {
            return None;
        }
        let mask = self.entries.len() - 1;
        let mut idx = slot_index(*id, mask);
        loop {
            match &self.entries[idx] {
                Some((k, v)) if k == id => return Some(v),
                Some(_) => idx = (idx + 1) & mask,
                None => return None,
            }
        }
    }
    fn grow(&mut self, new_cap: usize) {
        let mut next = Vec::with_capacity(new_cap);
        next.resize_with(new_cap, || None);
        let mask = new_cap - 1;
        for entry in self.entries.drain(..).flatten() {
            let mut idx = slot_index(entry.0, mask);
            while next[idx].is_some() {
                idx = (idx + 1) & mask;
            }
            next[idx] = Some(entry);
        }
        self.entries = next;
    }
    pub(super) fn insert(&mut self, id: crate::SlotId, value: T) {
        if self.entries.is_empty() {
            self.grow(4);
        } else if (self.len + 1) * 10 > self.entries.len() * 7 {
            self.grow(self.entries.len() * 2);
        }
        let mask = self.entries.len() - 1;
        let mut idx = slot_index(id, mask);
        loop {
            match &mut self.entries[idx] {
                Some((k, v)) if *k == id => {
                    *v = value;
                    return;
                }
                Some(_) => idx = (idx + 1) & mask,
                slot @ None => {
                    *slot = Some((id, value));
                    self.len += 1;
                    return;
                }
            }
        }
    }
    pub(super) fn remove(&mut self, id: &crate::SlotId) {
        if self.len == 0 {
            return;
        }
        let mask = self.entries.len() - 1;
        let mut hole = slot_index(*id, mask);
        loop {
            match &self.entries[hole] {
                Some((k, _)) if k == id => break,
                Some(_) => hole = (hole + 1) & mask,
                None => return,
            }
        }
        self.entries[hole] = None;
        self.len -= 1;
        let mut next = (hole + 1) & mask;
        while let Some((k, _)) = &self.entries[next] {
            let home = slot_index(*k, mask);
            if (hole.wrapping_sub(home) & mask) < (next.wrapping_sub(home) & mask) {
                self.entries[hole] = self.entries[next].take();
                hole = next;
            }
            next = (next + 1) & mask;
        }
    }
    pub(super) fn extend(&mut self, other: Self) {
        if other.len == 0 {
            return;
        }
        let need = self.len + other.len;
        if self.entries.is_empty() {
            self.grow((need * 10 / 7 + 1).next_power_of_two().max(4));
        } else if need * 10 > self.entries.len() * 7 {
            let cap = (need * 10 / 7 + 1)
                .next_power_of_two()
                .max(self.entries.len() * 2);
            self.grow(cap);
        }
        for (id, value) in other.entries.into_iter().flatten() {
            self.insert(id, value);
        }
    }
}

#[inline]
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Compact open-addressing map keyed by `String`, using backward-shift deletion.
struct StrMap<T> {
    entries: Vec<Option<(u64, String, T)>>,
    len: usize,
}
impl<T> Default for StrMap<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            len: 0,
        }
    }
}
impl<T> StrMap<T> {
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn get(&self, key: &str) -> Option<&T> {
        if self.len == 0 {
            return None;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &self.entries[idx] {
                Some((h, k, v)) if *h == hash && k == key => return Some(v),
                Some(_) => idx = (idx + 1) & mask,
                None => return None,
            }
        }
    }
    fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        if self.len == 0 {
            return None;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &self.entries[idx] {
                Some((h, k, _)) if *h == hash && k == key => {
                    return self.entries[idx].as_mut().map(|(_, _, v)| v);
                }
                Some(_) => idx = (idx + 1) & mask,
                None => return None,
            }
        }
    }
    fn grow(&mut self, new_cap: usize) {
        let mut next = Vec::with_capacity(new_cap);
        next.resize_with(new_cap, || None);
        let mask = new_cap - 1;
        for entry in self.entries.drain(..).flatten() {
            let mut idx = (entry.0 as usize) & mask;
            while next[idx].is_some() {
                idx = (idx + 1) & mask;
            }
            next[idx] = Some(entry);
        }
        self.entries = next;
    }
    /// Insert `(key, value)` and return `true` if `key` was not already present.
    fn insert(&mut self, key: String, value: T) -> bool {
        if self.entries.is_empty() {
            self.grow(4);
        } else if (self.len + 1) * 10 > self.entries.len() * 7 {
            self.grow(self.entries.len() * 2);
        }
        let hash = fnv1a(&key);
        let mask = self.entries.len() - 1;
        let mut idx = (hash as usize) & mask;
        loop {
            match &mut self.entries[idx] {
                Some((h, k, v)) if *h == hash && *k == key => {
                    *v = value;
                    return false;
                }
                Some(_) => idx = (idx + 1) & mask,
                slot @ None => {
                    *slot = Some((hash, key, value));
                    self.len += 1;
                    return true;
                }
            }
        }
    }
    fn remove(&mut self, key: &str) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let hash = fnv1a(key);
        let mask = self.entries.len() - 1;
        let mut hole = (hash as usize) & mask;
        loop {
            match &self.entries[hole] {
                Some((h, k, _)) if *h == hash && k == key => break,
                Some(_) => hole = (hole + 1) & mask,
                None => return None,
            }
        }
        let removed = self.entries[hole].take().map(|(_, _, v)| v);
        self.len -= 1;
        let mut next = (hole + 1) & mask;
        while let Some((h, _, _)) = &self.entries[next] {
            let home = (*h as usize) & mask;
            if (hole.wrapping_sub(home) & mask) < (next.wrapping_sub(home) & mask) {
                self.entries[hole] = self.entries[next].take();
                hole = next;
            }
            next = (next + 1) & mask;
        }
        removed
    }
    fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter_map(|e| e.as_ref().map(|(_, k, _)| k.as_str()))
    }
    fn into_iter(self) -> impl Iterator<Item = (String, T)> {
        self.entries.into_iter().flatten().map(|(_, k, v)| (k, v))
    }
}

/// The deepest occurrence prefix `{path}:{len}:{key}` in `s` and its immediate parent
/// occurrence prefix (if nested). Each occurrence segment is parsed left-to-right so
/// identities containing `/` stay intact.
fn deepest_and_parent_occurrence(s: &str) -> (Option<&str>, Option<&str>) {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    let mut prev: Option<&str> = None;
    let mut deepest: Option<&str> = None;
    while pos < bytes.len() {
        let Some(rel_colon) = bytes[pos..].iter().position(|&b| b == b':') else {
            break;
        };
        let colon = pos + rel_colon;
        let rest = &bytes[colon + 1..];
        let Some(len_end) = rest.iter().position(|&b| b == b':') else {
            break;
        };
        if len_end == 0 {
            break;
        }
        let mut len = 0usize;
        let mut ok = true;
        for &b in &rest[..len_end] {
            if !b.is_ascii_digit() {
                ok = false;
                break;
            }
            match len
                .checked_mul(10)
                .and_then(|n| n.checked_add(usize::from(b - b'0')))
            {
                Some(n) => len = n,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            break;
        }
        let end = colon + 1 + len_end + 1 + len;
        if end > bytes.len() || (end < bytes.len() && bytes[end] != b'/') {
            break;
        }
        prev = deepest;
        deepest = Some(&s[..end]);
        pos = if end < bytes.len() { end + 1 } else { end };
    }
    (deepest, prev)
}

#[inline]
fn is_under(key: &str, prefix: &str) -> bool {
    key.starts_with(prefix) && (key.len() == prefix.len() || key.as_bytes()[prefix.len()] == b'/')
}

#[derive(Default)]
struct OccBucket {
    /// Whether `entries` holds the exact occurrence address itself.
    exact: bool,
    /// Full keys strictly below this occurrence (typically 0 for frames, 1 for sites).
    under: Vec<String>,
    /// Immediate nested occurrence prefixes under this one.
    children: StrMap<()>,
}

/// Path-keyed map with O(1) lookup, O(1) insert at every nesting depth, and O(subtree)
/// prefix removal.
struct PrefixMap<T> {
    entries: StrMap<T>,
    occ: StrMap<OccBucket>,
    plain: BTreeMap<String, ()>,
}
impl<T> Default for PrefixMap<T> {
    fn default() -> Self {
        Self {
            entries: StrMap::default(),
            occ: StrMap::default(),
            plain: BTreeMap::new(),
        }
    }
}
impl<T> PrefixMap<T> {
    fn get(&self, key: &str) -> Option<&T> {
        self.entries.get(key)
    }
    fn contains_key(&self, key: &str) -> bool {
        self.entries.get(key).is_some()
    }
    fn ensure_occ(&mut self, occ_key: &str) {
        if self.occ.get(occ_key).is_some() {
            return;
        }
        let (_, parent) = deepest_and_parent_occurrence(occ_key);
        let parent_owned = parent.map(String::from);
        self.occ.insert(occ_key.into(), OccBucket::default());
        if let Some(p) = parent_owned {
            self.ensure_occ(&p);
            self.occ
                .get_mut(&p)
                .unwrap()
                .children
                .insert(occ_key.into(), ());
        }
    }
    fn insert(&mut self, key: String, value: T) {
        let is_new = self.entries.insert(key.clone(), value);
        if !is_new {
            return;
        }
        let (deepest, _) = deepest_and_parent_occurrence(&key);
        match deepest {
            Some(occ_key) => {
                if occ_key.len() == key.len() {
                    self.ensure_occ(&key);
                    self.occ.get_mut(&key).unwrap().exact = true;
                } else {
                    let occ_owned = String::from(occ_key);
                    self.ensure_occ(&occ_owned);
                    self.occ.get_mut(&occ_owned).unwrap().under.push(key);
                }
            }
            None => {
                self.plain.insert(key, ());
            }
        }
    }
    fn prune_empty_occ(&mut self, occ_key: &str) {
        let mut cur = String::from(occ_key);
        loop {
            let empty = self
                .occ
                .get(&cur)
                .is_some_and(|b| !b.exact && b.under.is_empty() && b.children.is_empty());
            if !empty {
                break;
            }
            self.occ.remove(&cur);
            let (_, parent) = deepest_and_parent_occurrence(&cur);
            let Some(p) = parent.map(String::from) else {
                break;
            };
            if let Some(pb) = self.occ.get_mut(&p) {
                pb.children.remove(&cur);
            }
            cur = p;
        }
    }
    fn drop_occ_tree(&mut self, occ_key: &str, prefix: &str, stays: &impl Fn(&str) -> bool) {
        let children: Vec<String> = match self.occ.get(occ_key) {
            Some(b) => b.children.keys().map(String::from).collect(),
            None => return,
        };
        for child in children {
            self.drop_occ_tree(&child, prefix, stays);
        }
        if let Some(b) = self.occ.get_mut(occ_key) {
            let exact = occ_key.len() >= prefix.len();
            if b.exact && (exact || is_under(occ_key, prefix)) && !stays(occ_key) {
                b.exact = false;
                self.entries.remove(occ_key);
            }
            let mut i = 0;
            while i < b.under.len() {
                let matches = exact || is_under(&b.under[i], prefix);
                if matches && !stays(&b.under[i]) {
                    let removed = b.under.swap_remove(i);
                    self.entries.remove(&removed);
                } else {
                    i += 1;
                }
            }
        }
        self.prune_empty_occ(occ_key);
    }
    fn drop_under(&mut self, prefix: &str, stays: impl Fn(&str) -> bool) {
        if self.entries.is_empty() {
            return;
        }
        let (deepest, _) = deepest_and_parent_occurrence(prefix);
        if let Some(occ_key) = deepest {
            let occ_owned = String::from(occ_key);
            self.drop_occ_tree(&occ_owned, prefix, &stays);
            return;
        }
        let plain_drop: Vec<String> = self
            .plain
            .range::<str, _>((
                core::ops::Bound::Included(prefix),
                core::ops::Bound::Unbounded,
            ))
            .take_while(|(k, _)| k.starts_with(prefix))
            .filter(|(k, _)| is_under(k, prefix))
            .filter(|(k, _)| !stays(k))
            .map(|(k, _)| k.clone())
            .collect();
        for k in plain_drop {
            self.plain.remove(&k);
            self.entries.remove(&k);
        }
        let occ_roots: Vec<String> = self
            .occ
            .keys()
            .filter(|k| is_under(k, prefix))
            .map(String::from)
            .collect();
        for root in occ_roots {
            self.drop_occ_tree(&root, prefix, &stays);
        }
    }
    fn extend(&mut self, other: Self) {
        for (k, v) in other.entries.into_iter() {
            self.insert(k, v);
        }
    }
}

/// Only frames with locals and sites that take input need an index.
pub struct Instances<V> {
    pub(super) fields: SlotMap<Vec<(crate::scene_delta::Field, Option<V>)>>,
    frames: PrefixMap<Rc<Frame<V>>>,
    sites: PrefixMap<(u32, Context<V>)>,
}
impl<V> Default for Instances<V> {
    fn default() -> Self {
        Self {
            fields: SlotMap::default(),
            frames: PrefixMap::default(),
            sites: PrefixMap::default(),
        }
    }
}
impl<V> Instances<V> {
    /// The fields cached for a row, as its last render evaluated them.
    pub fn fields(&self, id: crate::SlotId) -> &[(crate::scene_delta::Field, Option<V>)] {
        self.fields.get(&id).map_or(&[], |fields| fields)
    }
}
impl<V: Clone> Instances<V> {
    pub fn enter<E>(
        &mut self,
        previous: &Self,
        writes: &LocalWrites<V>,
        outer: &Context<V>,
        address: String,
        item: Option<V>,
        index: usize,
        init: impl FnOnce() -> Result<BTreeMap<u32, V>, E>,
    ) -> Result<Context<V>, E> {
        self.enter_in(previous, writes, outer, address, item, index, None, init)
    }
    pub fn enter_in<E>(
        &mut self,
        previous: &Self,
        writes: &LocalWrites<V>,
        outer: &Context<V>,
        address: String,
        value: Option<V>,
        index: impl Into<Option<usize>>,
        region: Option<u32>,
        init: impl FnOnce() -> Result<BTreeMap<u32, V>, E>,
    ) -> Result<Context<V>, E> {
        let mut locals = match previous.frames.get(&address) {
            Some(frame) => frame.locals.clone(),
            None => init()?,
        };
        if let Some(changes) = writes.get(&address) {
            locals.extend(changes.clone());
        }
        let has_locals = !locals.is_empty();
        let frame = Rc::new(Frame {
            region,
            outer: outer.clone(),
            address,
            value,
            index: index.into(),
            locals,
        });
        if has_locals {
            self.frames.insert(frame.address.clone(), frame.clone());
        }
        Ok(Context(Some(frame)))
    }
    pub fn bind(&mut self, key: String, site: u32, context: &Context<V>) {
        self.sites.insert(key, (site, context.clone()));
    }
    pub fn site(&self, key: &str) -> Option<&(u32, Context<V>)> {
        self.sites.get(key)
    }
    /// Install a render of some occurrences: every frame and site at or under each of
    /// `replaced`'s prefixes and every field of `dropped` go, then `render`'s come in.
    pub fn patch(&mut self, replaced: &[String], dropped: &[crate::SlotId], render: Self) {
        // A key the render holds is taken from it below, where it replaces what stands:
        // only a key the render no longer has is removed.
        for prefix in replaced {
            self.frames
                .drop_under(prefix, |k| render.frames.contains_key(k));
            self.sites
                .drop_under(prefix, |k| render.sites.contains_key(k));
        }
        for id in dropped {
            self.fields.remove(id);
        }
        self.fields.extend(render.fields);
        self.frames.extend(render.frames);
        self.sites.extend(render.sites);
    }
}

impl<V: Clone> Instances<V> {
    /// A tab panel whose contents were made at `address`, its node's site. It is held as a
    /// frame without locals, so it lasts while a render keeps the panel and goes with it.
    pub fn make(&mut self, address: String) {
        let frame = Rc::new(Frame {
            region: None,
            outer: Context::default(),
            address: address.clone(),
            value: None,
            index: None,
            locals: BTreeMap::new(),
        });
        self.frames.insert(address, frame);
    }
    /// Whether the contents of the tab panel at `address` were made.
    pub fn made(&self, address: &str) -> bool {
        self.frames.contains_key(address)
    }
}

#[cfg(test)]
mod tests {
    use super::{deepest_and_parent_occurrence, PrefixMap, SlotMap};
    use crate::SlotId;
    use alloc::{format, string::String};

    #[test]
    fn prefix_map_handles_occurrence_nested_slash_and_plain() {
        assert_eq!(
            deepest_and_parent_occurrence("/0:6:n:5000"),
            (Some("/0:6:n:5000"), None)
        );
        assert_eq!(
            deepest_and_parent_occurrence("/0:6:n:5000/1"),
            (Some("/0:6:n:5000"), None)
        );
        assert_eq!(
            deepest_and_parent_occurrence("/0:3:a/b/1"),
            (Some("/0:3:a/b"), None)
        );
        assert_eq!(
            deepest_and_parent_occurrence("/0:3:a/b/1/0:2:k1/0"),
            (Some("/0:3:a/b/1/0:2:k1"), Some("/0:3:a/b"))
        );
        assert_eq!(deepest_and_parent_occurrence("/0/1"), (None, None));

        let mut map = PrefixMap::default();
        map.insert(String::from("/0:3:a/b"), 1);
        map.insert(String::from("/0:3:a/b/1"), 2);
        map.insert(String::from("/0:3:a/b/1/0:2:k1"), 3);
        map.insert(String::from("/0:3:a/b/1/0:2:k1/0"), 4);
        map.insert(String::from("/0:3:a/c"), 5);
        map.insert(String::from("/0/2"), 6);
        map.drop_under("/0:3:a/b/1/0:2:k1", |k| k == "/0:3:a/b/1/0:2:k1");
        assert_eq!(map.get("/0:3:a/b/1/0:2:k1"), Some(&3));
        assert_eq!(map.get("/0:3:a/b/1/0:2:k1/0"), None);
        assert_eq!(map.get("/0:3:a/b"), Some(&1));
        map.drop_under("/0:3:a/b", |_| false);
        assert_eq!(map.get("/0:3:a/b"), None);
        assert_eq!(map.get("/0:3:a/b/1"), None);
        assert_eq!(map.get("/0:3:a/b/1/0:2:k1"), None);
        assert_eq!(map.get("/0:3:a/c"), Some(&5));
        assert_eq!(map.get("/0/2"), Some(&6));

        // Nested 1,000-row list inside one outer occurrence stays O(N) and cleans up whole.
        for i in 0..1_000 {
            let id = format!("n:{i}");
            let k = format!("/0:4:list/1/0:{}:{id}/0", id.len());
            map.insert(k, i);
        }
        map.drop_under("/0:4:list/1/0:4:n:42", |_| false);
        assert_eq!(map.get("/0:4:list/1/0:4:n:42/0"), None);
        assert_eq!(map.get("/0:4:list/1/0:4:n:43/0"), Some(&43));
        map.drop_under("/0:4:list", |_| false);
        assert_eq!(map.get("/0:4:list/1/0:4:n:43/0"), None);
    }

    #[test]
    fn slot_map_insert_lookup_remove() {
        let mut map = SlotMap::default();
        for i in 0..500u32 {
            let id = SlotId {
                slot: i,
                generation: i % 3,
            };
            map.insert(id, format!("v{i}"));
        }
        for i in (0..500u32).step_by(2) {
            let id = SlotId {
                slot: i,
                generation: i % 3,
            };
            map.remove(&id);
        }
        for i in 0..500u32 {
            let id = SlotId {
                slot: i,
                generation: i % 3,
            };
            if i % 2 == 0 {
                assert_eq!(map.get(&id), None);
            } else {
                assert_eq!(
                    map.get(&id).map(String::as_str),
                    Some(format!("v{i}").as_str())
                );
            }
        }
    }
}
