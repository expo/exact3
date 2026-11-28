//! Shape zero is empty. Dictionary objects retain their ordered key/value slots.
use super::*;
use std::sync::Arc;
use wire::{invalid, require, Checked, Reader, WriteWire};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ShapeId(pub u32);
pub(crate) const DICTIONARY: ShapeId = ShapeId(u32::MAX);
pub(super) const INLINE: usize = 4;
const CAP: usize = 16384;
pub(super) fn node_charge(name_len: usize) -> Option<usize> {
    96usize.checked_add(name_len)
}
#[derive(Clone)]
struct Node {
    parent: ShapeId,
    name: Arc<[u8]>,
    count: u8,
}
#[derive(Default, Clone)]
pub(crate) struct Shapes {
    nodes: Vec<Node>,
    edges: BTreeMap<(ShapeId, Arc<[u8]>), ShapeId>,
    pub charge: usize,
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
        self.find_slot(id, |candidate| Ok(candidate == name))
            .ok()
            .flatten()
    }

    pub(super) fn find_slot(
        &self,
        mut id: ShapeId,
        mut matches: impl FnMut(&[u8]) -> Run<bool>,
    ) -> Run<Option<usize>> {
        while let Some(n) = self.node(id) {
            if matches(&n.name)? {
                return Ok(Some(n.count as usize * 2));
            }
            id = n.parent;
        }
        Ok(None)
    }
    pub fn parent(&self, id: ShapeId) -> ShapeId {
        self.node(id).map_or(ShapeId(0), |node| node.parent)
    }
    fn insert(&mut self, parent: ShapeId, name: Arc<[u8]>, count: usize) -> Run<ShapeId> {
        let id = ShapeId(self.nodes.len() as u32 + 1);
        self.charge = node_charge(name.len())
            .and_then(|charge| self.charge.checked_add(charge))
            .ok_or_else(oom)?;
        self.edges.insert((parent, name.clone()), id);
        self.nodes.push(Node {
            parent,
            name,
            count: count as u8 + 1,
        });
        Ok(id)
    }
    pub(crate) fn declared_edge(&self, parent: ShapeId, key: &[u8]) -> Checked<ShapeId> {
        if parent == DICTIONARY {
            return Ok(parent);
        }
        if let Some(id) = self.edges.get(&(parent, Arc::from(key))) {
            return Ok(*id);
        }
        if self.full() || self.count(parent) == Some(64) {
            return Ok(DICTIONARY);
        }
        Err(invalid("missing declared shape"))
    }
    pub fn full(&self) -> bool {
        self.nodes.len() + 1 >= CAP
    }
    pub fn encode(&self, w: &mut Vec<u8>) {
        w.word(self.nodes.len() as u32);
        for n in &self.nodes {
            w.word(n.parent.0);
            w.blob(&n.name);
        }
    }
    pub fn decode(r: &mut Reader<'_>, cap: usize) -> Checked<Self> {
        let n = r.word()? as usize;
        require(n < CAP, "shape count")?;
        let mut t = Self::default();
        for _ in 0..n {
            let parent = ShapeId(r.word()?);
            let bytes = r.blob()?;
            require(
                node_charge(bytes.len())
                    .is_some_and(|charge| charge <= cap.saturating_sub(t.charge)),
                "shape cap",
            )?;
            string::Index::measure(bytes)?;
            let name: Arc<[u8]> = bytes.into();
            let count = t.count(parent).ok_or_else(|| invalid("shape parent"))?;
            require(
                count < 64
                    && !t.edges.contains_key(&(parent, name.clone()))
                    && t.slot(parent, &name).is_none(),
                "shape transition",
            )?;
            t.insert(parent, name, count)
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
                    if let Some(next) = self.edges.get(&(id, Arc::from(bytes.as_slice()))) {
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
    fn names(&self, mut id: ShapeId) -> Vec<Arc<[u8]>> {
        let mut out = Vec::new();
        while let Some(node) = self.node(id) {
            out.push(node.name.clone());
            id = node.parent
        }
        out.reverse();
        out
    }
}
impl Realm {
    pub(super) fn shaped_slot(&mut self, shape: ShapeId, key: seam::Key<'_>) -> Run<Option<usize>> {
        let name = match key {
            seam::Key::Name(name) => name,
            seam::Key::Word(value) => match self.state.heap.record_bytes(value, K::String) {
                Ok(bytes) => bytes,
                Err(_) => return Ok(None),
            },
        };
        let mut meter = meter!(self);
        self.state.shapes.find_slot(shape, |candidate| {
            meter.pay(1)?;
            meter.equal_bytes(candidate, name)
        })
    }

    pub(crate) fn transition(&mut self, parent: ShapeId, name: &[u8]) -> Run<ShapeId> {
        let Some(count) = self.state.shapes.count(parent) else {
            return Ok(DICTIONARY);
        };
        let charge = node_charge(name.len()).ok_or_else(oom)?;
        let key: Arc<[u8]> = name.into();
        if let Some(&id) = self.state.shapes.edges.get(&(parent, key.clone())) {
            return Ok(id);
        }
        if count >= 64 || self.state.shapes.nodes.len() + 1 >= CAP {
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
    fn slot_location(&self, obj: V, slot: usize) -> Run<(V, usize)> {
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
        if v == V::UNDEFINED && self.state.views.contains_key(&obj.reference().unwrap().1) {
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
        for name in self.state.shapes.names(shape) {
            let key = self.name_string(&name)?;
            self.root(key)?;
            out.push(key)
        }
        Ok(out)
    }
    pub(super) fn pack_object(&mut self, shape: ShapeId, pairs: &[V], old: Option<V>) -> Run<V> {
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
            shapes.insert(ShapeId(0), Arc::from(&b"x"[..]), 0),
            Err(oom())
        );
        assert!(shapes.nodes.is_empty() && shapes.edges.is_empty());
    }
}
