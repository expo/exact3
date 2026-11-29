//! Shape zero is empty. Dictionary objects retain their ordered key/value slots.
use super::*;
use std::sync::Arc;
use wire::{invalid, require, Checked, Reader, WriteWire};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ShapeId(pub u32);
pub(crate) const DICTIONARY: ShapeId = ShapeId(u32::MAX);
#[cfg(not(feature = "inline-8"))]
pub(super) const INLINE: usize = 4;
#[cfg(feature = "inline-8")]
pub(super) const INLINE: usize = 8;
/// From fuel schedule 7 a symbol key enters a shape transition on an object
/// with fewer properties than this; a larger object becomes a dictionary, as
/// before, since a cached read pays its cold lookup and a shape is walked from
/// its newest key while a dictionary is scanned from its oldest.
pub(super) const SYMBOL_FIELDS: usize = 16;
const CAP: usize = 16384;
/// The parent word of an image's shape node whose key is a symbol: the
/// symbol's value word follows in place of a name. Parents are below `CAP`.
/// A retired node is written as such a node with parent 0 and word 0.
const SYMBOL_NODE: u32 = 1 << 31;
/// Inserts `id` into an ascending list.
fn ordered_insert(list: &mut Vec<u32>, id: u32) {
    let at = list.partition_point(|&other| other < id);
    list.insert(at, id);
}
pub(super) fn node_charge(name_len: usize) -> Option<usize> {
    96usize.checked_add(name_len)
}
/// A shape transition's key: a string's bytes, or from fuel schedule 7 a
/// symbol's value word. The collector keeps a symbol while a live object's
/// shape descends from a transition naming it, and retires the transition,
/// with every shape below it, once none does: no object can reach a retired
/// node, and its identity is reused by a later transition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShapeKey {
    Name(Arc<[u8]>),
    Symbol(u64),
    Retired,
}
impl ShapeKey {
    fn charge(&self) -> Option<usize> {
        match self {
            Self::Name(name) => node_charge(name.len()),
            Self::Symbol(_) => node_charge(8),
            Self::Retired => Some(0),
        }
    }
    fn is_name(&self, name: &[u8]) -> bool {
        matches!(self, Self::Name(own) if **own == *name)
    }
}
#[derive(Clone)]
struct Node {
    parent: ShapeId,
    key: ShapeKey,
    count: u8,
    /// Whether this node or an ancestor is keyed by a symbol.
    symbols: bool,
}
#[derive(Default, Clone)]
pub(crate) struct Shapes {
    nodes: Vec<Node>,
    edges: BTreeMap<(ShapeId, ShapeKey), ShapeId>,
    pub charge: usize,
    /// The nodes keyed by a symbol or below one, in identity order: the only
    /// ones the collector visits.
    bearing: Vec<u32>,
    /// Retired nodes in identity order, each reused by a later transition
    /// from a parent of lower identity, so a node's identity always exceeds
    /// its parent's and a parent precedes its children in an image.
    free: Vec<u32>,
}
impl Shapes {
    #[cfg(test)]
    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }
    fn node(&self, id: ShapeId) -> Option<&Node> {
        self.nodes.get((id.0 as usize).checked_sub(1)?)
    }

    pub(super) fn count(&self, id: ShapeId) -> Option<usize> {
        if id.0 == 0 {
            return Some(0);
        }
        self.node(id).map(|n| n.count as usize)
    }
    pub(super) fn slot(&self, id: ShapeId, name: &[u8]) -> Option<usize> {
        self.find_slot(id, |candidate| Ok(candidate.is_name(name)))
            .ok()
            .flatten()
    }

    pub(super) fn find_slot(
        &self,
        mut id: ShapeId,
        mut matches: impl FnMut(&ShapeKey) -> Run<bool>,
    ) -> Run<Option<usize>> {
        while let Some(n) = self.node(id) {
            if matches(&n.key)? {
                return Ok(Some(n.count as usize * 2));
            }
            id = n.parent;
        }
        Ok(None)
    }
    pub fn parent(&self, id: ShapeId) -> ShapeId {
        self.node(id).map_or(ShapeId(0), |node| node.parent)
    }
    fn insert(&mut self, parent: ShapeId, key: ShapeKey, count: usize) -> Run<ShapeId> {
        let reuse = self.free.partition_point(|&id| id <= parent.0);
        let id = self
            .free
            .get(reuse)
            .map_or(ShapeId(self.nodes.len() as u32 + 1), |&id| ShapeId(id));
        self.place(id, parent, key, count)
    }
    /// Puts a node at `id`, a retired identity or the next new one.
    fn place(&mut self, id: ShapeId, parent: ShapeId, key: ShapeKey, count: usize) -> Run<ShapeId> {
        self.charge = key
            .charge()
            .and_then(|charge| self.charge.checked_add(charge))
            .ok_or_else(oom)?;
        let reused = match self.free.binary_search(&id.0) {
            Ok(at) => {
                self.free.remove(at);
                true
            }
            Err(_) => false,
        };
        let node = if key == ShapeKey::Retired {
            ordered_insert(&mut self.free, id.0);
            Node {
                parent: ShapeId(0),
                key,
                count: 0,
                symbols: false,
            }
        } else {
            self.edges.insert((parent, key.clone()), id);
            let symbols = matches!(key, ShapeKey::Symbol(_)) || self.has_symbols(parent);
            if symbols {
                ordered_insert(&mut self.bearing, id.0);
            }
            Node {
                parent,
                symbols,
                key,
                count: count as u8 + 1,
            }
        };
        if reused {
            self.nodes[id.0 as usize - 1] = node;
        } else {
            self.nodes.push(node);
        }
        Ok(id)
    }
    /// Whether a transition from `parent` has an identity to take.
    fn has_room(&self, parent: ShapeId) -> bool {
        self.nodes.len() + 1 < CAP || self.free.last().is_some_and(|&id| id > parent.0)
    }
    /// The symbol nodes, as identity and symbol.
    pub(crate) fn symbol_nodes(&self) -> impl Iterator<Item = (ShapeId, V)> + '_ {
        self.bearing
            .iter()
            .filter_map(|&id| match self.node(ShapeId(id))?.key {
                ShapeKey::Symbol(bits) => Some((ShapeId(id), V::word(bits))),
                _ => None,
            })
    }
    /// The symbol node `id` names, if `id` and every node below it up to the
    /// next symbol-free ancestor are to be visited: its key's symbol and its
    /// parent.
    pub(crate) fn symbol_step(&self, id: ShapeId) -> Option<(Option<V>, ShapeId)> {
        let node = self.node(id).filter(|n| n.symbols)?;
        let symbol = match node.key {
            ShapeKey::Symbol(bits) => Some(V::word(bits)),
            _ => None,
        };
        Some((symbol, node.parent))
    }
    /// Retires each node in `dead` (in identity order) and every node below
    /// it; returns how many it retired. A child's identity exceeds its
    /// parent's and every node below a symbol node bears a symbol, so one
    /// pass over the symbol-bearing nodes in identity order finds them all.
    pub(crate) fn retire(&mut self, dead: &[ShapeId]) -> usize {
        let mut retired = 0;
        let bearing = std::mem::take(&mut self.bearing);
        let mut kept = Vec::with_capacity(bearing.len());
        for id in bearing {
            let Some(node) = self.node(ShapeId(id)) else {
                continue;
            };
            let gone = dead.binary_search(&ShapeId(id)).is_ok()
                || self
                    .node(node.parent)
                    .is_some_and(|parent| parent.key == ShapeKey::Retired);
            if !gone {
                kept.push(id);
                continue;
            }
            let node = &mut self.nodes[id as usize - 1];
            let key = std::mem::replace(&mut node.key, ShapeKey::Retired);
            let parent = std::mem::replace(&mut node.parent, ShapeId(0));
            node.count = 0;
            node.symbols = false;
            self.charge = self.charge.saturating_sub(key.charge().unwrap_or(0));
            self.edges.remove(&(parent, key));
            ordered_insert(&mut self.free, id);
            retired += 1;
        }
        self.bearing = kept;
        retired
    }
    /// Whether any key of shape `id` is a symbol.
    pub(super) fn has_symbols(&self, id: ShapeId) -> bool {
        self.node(id).is_some_and(|n| n.symbols)
    }
    /// The symbols shape transitions name.
    pub(crate) fn symbols(&self) -> impl Iterator<Item = V> + '_ {
        self.symbol_nodes().map(|(_, symbol)| symbol)
    }
    pub(crate) fn declared_edge(&self, parent: ShapeId, key: &[u8]) -> Checked<ShapeId> {
        if parent == DICTIONARY {
            return Ok(parent);
        }
        if let Some(id) = self.edges.get(&(parent, ShapeKey::Name(Arc::from(key)))) {
            return Ok(*id);
        }
        if self.full() || self.count(parent) == Some(64) {
            return Ok(DICTIONARY);
        }
        Err(invalid("missing declared shape"))
    }
    /// The nodes the table holds.
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn full(&self) -> bool {
        self.nodes.len() + 1 >= CAP
    }
    pub fn encode(&self, w: &mut Vec<u8>) {
        w.word(self.nodes.len() as u32);
        for n in &self.nodes {
            match &n.key {
                ShapeKey::Name(name) => {
                    w.word(n.parent.0);
                    w.blob(name);
                }
                ShapeKey::Symbol(bits) => {
                    w.word(n.parent.0 | SYMBOL_NODE);
                    w.long(*bits);
                }
                ShapeKey::Retired => {
                    w.word(SYMBOL_NODE);
                    w.long(0);
                }
            }
        }
    }
    /// The table an image holds, written under fuel schedule `schedule`. A
    /// name's charge is checked before the name is measured or copied; a
    /// symbol or retired node is admitted only from schedule 7, a symbol node
    /// only under a parent of fewer than `SYMBOL_FIELDS` properties.
    pub fn decode(r: &mut Reader<'_>, cap: usize, schedule: u32) -> Checked<Self> {
        let n = r.word()? as usize;
        require(n < CAP, "shape count")?;
        let mut t = Self::default();
        for _ in 0..n {
            let id = ShapeId(t.nodes.len() as u32 + 1);
            let word = r.word()?;
            let parent = ShapeId(word & !SYMBOL_NODE);
            let fits = |charge: Option<usize>, t: &Self| {
                charge.is_some_and(|charge| charge <= cap.saturating_sub(t.charge))
            };
            let key = if word & SYMBOL_NODE != 0 {
                require(schedule >= 7, "shape symbol")?;
                // Checked against the heap once it is decoded (`check_symbols`).
                let bits = r.long()?;
                if bits == 0 && parent.0 == 0 {
                    t.place(id, parent, ShapeKey::Retired, 0)
                        .map_err(|_| invalid("shape cap"))?;
                    continue;
                }
                require(V::word(bits).handle_id(K::Symbol).is_some(), "shape symbol")?;
                require(
                    t.count(parent).is_some_and(|count| count < SYMBOL_FIELDS),
                    "shape symbol",
                )?;
                ShapeKey::Symbol(bits)
            } else {
                let bytes = r.blob()?;
                require(fits(node_charge(bytes.len()), &t), "shape cap")?;
                string::Index::measure(bytes)?;
                ShapeKey::Name(bytes.into())
            };
            require(fits(key.charge(), &t), "shape cap")?;
            let count = t.count(parent).ok_or_else(|| invalid("shape parent"))?;
            require(
                parent.0 < id.0 && t.node(parent).is_none_or(|p| p.key != ShapeKey::Retired),
                "shape parent",
            )?;
            let duplicate = t
                .find_slot(parent, |candidate| Ok(*candidate == key))
                .ok()
                .flatten()
                .is_some();
            require(
                count < 64 && !t.edges.contains_key(&(parent, key.clone())) && !duplicate,
                "shape transition",
            )?;
            t.place(id, parent, key, count)
                .map_err(|_| invalid("shape cap"))?;
        }
        Ok(t)
    }
    pub fn layouts(&self, program: Option<&VerifiedBytecode>) -> Checked<Vec<ShapeId>> {
        let Some(p) = program else { return Ok(vec![]) };
        p.0.shapes
            .iter()
            .map(|fields| {
                let mut id = ShapeId(0);
                for &k in fields {
                    let verify::Literal::String(bytes) = &p.0.constants[k as usize] else {
                        return Err(invalid("shape key"));
                    };
                    let key = ShapeKey::Name(Arc::from(bytes.as_slice()));
                    if let Some(next) = self.edges.get(&(id, key)) {
                        id = *next
                    } else if self.count(id) == Some(64) || self.nodes.len() + 1 >= CAP {
                        id = DICTIONARY;
                        break;
                    } else {
                        return Err(invalid("missing artifact layout"));
                    }
                }
                Ok(id)
            })
            .collect()
    }
    fn names(&self, mut id: ShapeId) -> Vec<ShapeKey> {
        let mut out = Vec::new();
        while let Some(node) = self.node(id) {
            out.push(node.key.clone());
            id = node.parent
        }
        out.reverse();
        out
    }
    /// Every symbol a decoded shape names is a live symbol of `heap`.
    pub(crate) fn check_symbols(&self, heap: &Heap) -> Checked<()> {
        for symbol in self.symbols() {
            let id = symbol
                .handle_id(K::Symbol)
                .ok_or_else(|| invalid("shape symbol"))?;
            require(heap.entry_for(id, K::Symbol).is_some(), "shape symbol")?;
        }
        Ok(())
    }
}
impl Realm {
    /// Interns or looks up the runtime atom id for a property key.
    #[inline]
    pub(crate) fn key_atom(&mut self, key: seam::Key<'_>) -> Option<u32> {
        match key {
            seam::Key::Name(name) => Some(self.caches.intern_bytes(name)),
            seam::Key::Word(value) => {
                if let Some(atom) = fast_map::PropertyCaches::symbol_atom(value) {
                    return Some(atom);
                }
                let id = value.handle_id(K::String)?;
                if let Some(atom) = self.caches.cached_string_atom(id) {
                    return Some(atom);
                }
                let bytes = self.state.heap.record_bytes(value, K::String).ok()?;
                let atom = self.caches.intern_bytes(bytes);
                self.caches.cache_string_atom(id, atom);
                Some(atom)
            }
        }
    }

    pub(super) fn shaped_slot(&mut self, shape: ShapeId, key: seam::Key<'_>) -> Run<Option<usize>> {
        let seeded = self.seeded(counts::Seed::KeyBytes);
        let atom = if !seeded { self.key_atom(key) } else { None };
        if let Some(atom) = atom {
            if let Some(&(slot, fuel)) = self.caches.shape_slots.get(&(shape.0, atom)) {
                self.spend(fuel)?;
                return Ok((slot != fast_map::CACHE_ABSENT).then_some(slot));
            }
        }
        let before = self.state.fuel;
        let result = self.shaped_slot_walk(shape, key)?;
        if let Some(atom) = atom {
            let slot = result.unwrap_or(fast_map::CACHE_ABSENT);
            self.caches
                .record_shape_slot(shape.0, atom, slot, self.state.fuel - before);
        }
        Ok(result)
    }

    fn shaped_slot_walk(&mut self, shape: ShapeId, key: seam::Key<'_>) -> Run<Option<usize>> {
        let name = match key {
            seam::Key::Name(name) => name,
            // A shape without symbol keys answers a symbol at once, as every
            // shape did before fuel schedule 7.
            seam::Key::Word(value) if value.handle_id(K::Symbol).is_some() => {
                if !self.state.shapes.has_symbols(shape) {
                    return Ok(None);
                }
                let mut meter = meter!(self);
                let symbol = ShapeKey::Symbol(value.bits());
                return self.state.shapes.find_slot(shape, |candidate| {
                    meter.pay(1)?;
                    Ok(*candidate == symbol)
                });
            }
            seam::Key::Word(value)
                if self.seeded(counts::Seed::KeyBytes) && !self.kind_matches(value, K::String) =>
            {
                return Ok(None)
            }
            seam::Key::Word(value) => match self.state.heap.record_bytes(value, K::String) {
                Ok(bytes) => bytes,
                Err(_) => return Ok(None),
            },
        };
        let mut meter = meter!(self);
        self.state.shapes.find_slot(shape, |candidate| {
            meter.pay(1)?;
            match candidate {
                ShapeKey::Name(candidate) => meter.equal_bytes(candidate, name),
                ShapeKey::Symbol(_) | ShapeKey::Retired => Ok(false),
            }
        })
    }

    pub(crate) fn transition(&mut self, parent: ShapeId, name: &[u8]) -> Run<ShapeId> {
        let atom = self.caches.intern_bytes(name);
        if let Some(&id) = self.caches.shape_edges.get(&(parent.0, atom)) {
            return Ok(id);
        }
        let next = self.transition_key(parent, ShapeKey::Name(name.into()))?;
        if next != DICTIONARY {
            self.caches.record_shape_edge(parent.0, atom, next);
        }
        Ok(next)
    }

    pub(crate) fn transition_string_value(&mut self, parent: ShapeId, key: V) -> Run<ShapeId> {
        if let Some(atom) = self.key_atom(seam::Key::Word(key)) {
            if let Some(&id) = self.caches.shape_edges.get(&(parent.0, atom)) {
                return Ok(id);
            }
            let bytes = self.state.heap.record_bytes(key, K::String)?.to_vec();
            let next = self.transition_key(parent, ShapeKey::Name(bytes.into()))?;
            if next != DICTIONARY {
                self.caches.record_shape_edge(parent.0, atom, next);
            }
            return Ok(next);
        }
        let bytes = self.state.heap.bytes(key)?.to_vec();
        self.transition(parent, &bytes)
    }

    pub(crate) fn transition_symbol(&mut self, parent: ShapeId, key: V) -> Run<ShapeId> {
        if let Some(atom) = fast_map::PropertyCaches::symbol_atom(key) {
            if let Some(&id) = self.caches.shape_edges.get(&(parent.0, atom)) {
                return Ok(id);
            }
            let next = self.transition_key(parent, ShapeKey::Symbol(key.bits()))?;
            if next != DICTIONARY {
                self.caches.record_shape_edge(parent.0, atom, next);
            }
            return Ok(next);
        }
        self.transition_key(parent, ShapeKey::Symbol(key.bits()))
    }

    pub(crate) fn transition_key(&mut self, parent: ShapeId, key: ShapeKey) -> Run<ShapeId> {
        let Some(count) = self.state.shapes.count(parent) else {
            return Ok(DICTIONARY);
        };
        let charge = key.charge().ok_or_else(oom)?;
        if let Some(&id) = self.state.shapes.edges.get(&(parent, key.clone())) {
            return Ok(id);
        }
        if count >= 64 || !self.state.shapes.has_room(parent) {
            return Ok(DICTIONARY);
        }
        self.reserve(charge)?;
        self.state.shapes.insert(parent, key, count)
    }
    pub(crate) fn object_shape(&self, obj: V) -> Run<ShapeId> {
        let id = self
            .state
            .heap
            .first_word(obj, K::Object)?
            .as_number()
            .ok_or_else(heap::type_error)?;
        Ok(ShapeId(id as u32))
    }
    pub(crate) fn empty_object(&mut self) -> Run<V> {
        self.record(
            K::Object,
            &[V::number(if self.state.shapes.full() {
                DICTIONARY.0 as f64
            } else {
                0.
            })],
            None,
        )
    }
    pub(crate) fn object_from_fields(&mut self, start: usize) -> Run<V> {
        let mut shape = if self.state.shapes.full() {
            DICTIONARY
        } else {
            ShapeId(0)
        };
        for index in (start..self.roots.len()).step_by(2) {
            let key = self.roots[index];
            if shape != DICTIONARY && self.shaped_slot(shape, seam::Key::Word(key))?.is_some() {
                return Err(Refusal::new("Shape", "duplicate record field").into());
            }
            let bytes = self.state.heap.bytes(key)?.to_vec();
            shape = self.transition(shape, &bytes)?;
        }
        let mut words = vec![V::number(shape.0 as f64)];
        words.extend_from_slice(&self.roots[start..]);
        self.pack_object(shape, &words[1..], None)
    }
    pub(super) fn field_count(&self, obj: V) -> Run<usize> {
        let id = self.object_shape(obj)?;
        if id == DICTIONARY {
            Ok(self.state.heap.bytes(obj)?.len() / 16)
        } else {
            self.state.shapes.count(id).ok_or_else(heap::type_error)
        }
    }
    pub(super) fn slot_location(&self, obj: V, slot: usize) -> Run<(V, usize)> {
        if self.object_shape(obj)? == DICTIONARY {
            return Ok((obj, slot));
        }
        let index = slot / 2;
        if index <= INLINE {
            Ok((obj, index))
        } else {
            Ok((self.word(obj, K::Object, INLINE + 1)?, index - INLINE - 1))
        }
    }
    pub(super) fn slot_value(&mut self, obj: V, slot: usize) -> Run<V> {
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::InlineSlot) {
            let (owner, index) = self.slot_location(obj, slot)?;
            let value = heap::word_at(self.state.heap.bytes(owner)?, index)?;
            return if value == V::UNDEFINED
                && self.state.views.contains_key(&obj.reference().unwrap().1)
            {
                self.read_view_slot(obj, slot)
            } else {
                Ok(value)
            };
        }
        // The shape and an inline value come from one read of the record.
        let heap = &self.state.heap;
        let record = heap.record_bytes(obj, K::Object)?;
        let shape = heap::word_at(record, 0)?
            .as_number()
            .ok_or_else(heap::type_error)?;
        let index = slot / 2;
        let v = if shape as u32 == DICTIONARY.0 {
            heap::word_at(record, slot)?
        } else if index <= INLINE {
            heap::word_at(record, index)?
        } else {
            let overflow = heap::word_at(record, INLINE + 1)?;
            heap::word_at(heap.bytes(overflow)?, index - INLINE - 1)?
        };
        if v == V::UNDEFINED
            && !self.state.views.is_empty()
            && self.state.views.contains_key(&obj.reference().unwrap().1)
        {
            self.read_view_slot(obj, slot)
        } else {
            Ok(v)
        }
    }
    pub(super) fn put_slot(&mut self, obj: V, slot: usize, value: V) -> Run<()> {
        self.materialize_record(obj)?;
        self.write_slot(obj, slot, value)
    }
    pub(super) fn write_slot(&mut self, obj: V, slot: usize, value: V) -> Run<()> {
        if let Some((_, id)) = obj.reference() {
            self.caches.note_object_write(id);
        }
        let (owner, i) = self.slot_location(obj, slot)?;
        self.state.heap.set_word(owner, i, value)
    }
    pub(super) fn keys_in_order(&mut self, obj: V) -> Run<Vec<V>> {
        let shape = self.object_shape(obj)?;
        if shape == DICTIONARY {
            let count = self.field_count(obj)?;
            self.spend(1)?;
            self.ensure_roots(&[], Some(obj), |_| count * 8)?;
            let mut keys = Vec::with_capacity(count);
            let mut words = self.state.heap.words(obj)?.skip(1).step_by(2);
            let mut meter = meter!(self);
            for start in (0..count).step_by(4096) {
                let batch = (count - start).min(4096);
                meter.pay(batch)?;
                keys.extend(words.by_ref().take(batch));
            }
            return Ok(keys);
        }
        let mut out = Vec::new();
        for key in self.state.shapes.names(shape) {
            let key = match key {
                ShapeKey::Name(name) => self.name_string(&name)?,
                ShapeKey::Symbol(bits) => V::word(bits),
                // No live object's shape descends from a retired node.
                ShapeKey::Retired => return Err(heap::type_error()),
            };
            self.root(key)?;
            out.push(key)
        }
        Ok(out)
    }
    pub(super) fn new_shaped_object(&mut self, shape: ShapeId, fields: usize) -> Run<V> {
        let mut buf = [V::UNDEFINED; 1 + INLINE + 1];
        buf[0] = V::number(shape.0 as f64);
        let len = if fields > INLINE {
            let extra = vec![V::UNDEFINED; fields - INLINE];
            let overflow = self.record(K::Slots, &extra, None)?;
            self.root(overflow)?;
            buf[1 + INLINE] = overflow;
            1 + INLINE + 1
        } else {
            1 + fields
        };
        self.record(K::Object, &buf[..len], None)
    }
    pub(super) fn pack_object(&mut self, shape: ShapeId, pairs: &[V], old: Option<V>) -> Run<V> {
        if let Some(old_obj) = old {
            if let Some((_, id)) = old_obj.reference() {
                self.caches.invalidate_dict(id);
            }
        }
        let mut words = vec![V::number(shape.0 as f64)];
        if shape == DICTIONARY {
            words.extend_from_slice(pairs)
        } else {
            let vals = pairs.iter().copied().skip(1).step_by(2);
            words.extend(vals.clone().take(INLINE));
            if pairs.len() / 2 > INLINE {
                let extra = vals.skip(INLINE).collect::<Vec<_>>();
                let overflow = self.record(K::Slots, &extra, None)?;
                self.root(overflow)?;
                words.push(overflow)
            }
        }
        self.record(K::Object, &words, old)
    }
    /// A shaped object's values in slot order, each after an undefined key.
    #[allow(dead_code)]
    pub(super) fn shaped_pairs(&mut self, obj: V) -> Run<Vec<V>> {
        let count = self.field_count(obj)?;
        let mut pairs = Vec::with_capacity(count * 2 + 2);
        for i in 0..count {
            pairs.extend([V::UNDEFINED, self.slot_value(obj, 2 * i + 2)?]);
        }
        Ok(pairs)
    }
    pub(super) fn pairs(&mut self, obj: V) -> Run<Vec<V>> {
        let keys = self.keys_in_order(obj)?;
        let mut pairs = Vec::with_capacity(keys.len() * 2);
        for (i, key) in keys.into_iter().enumerate() {
            pairs.extend([key, self.slot_value(obj, 2 * i + 2)?]);
        }
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_shape_lookup_and_charge_bounds() {
        let mut shapes = Shapes {
            charge: usize::MAX,
            ..Shapes::default()
        };
        for id in [ShapeId(0), DICTIONARY, ShapeId(1)] {
            assert!(shapes.names(id).is_empty());
        }
        assert_eq!(node_charge(usize::MAX), None);
        assert_eq!(
            shapes.insert(ShapeId(0), ShapeKey::Name(Arc::from(&b"x"[..])), 0),
            Err(oom())
        );
        assert!(shapes.nodes.is_empty() && shapes.edges.is_empty());
    }
}
