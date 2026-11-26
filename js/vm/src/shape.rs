//! Shape zero is empty. Dictionary objects retain their ordered key/value slots.
use super::*;
use std::sync::Arc;
use wire::{invalid, require, Checked, Reader, WriteWire};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ShapeId(pub u32);
pub(crate) const DICTIONARY: ShapeId = ShapeId(u32::MAX);
pub(super) const INLINE: usize = 4;
const CAP: usize = 16384;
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
    pub(super) fn count(&self, id: ShapeId) -> Option<usize> {
        if id.0 == 0 {
            return Some(0);
        }
        self.nodes.get(id.0 as usize - 1).map(|n| n.count as usize)
    }
    pub fn slot(&self, mut id: ShapeId, name: &[u8]) -> Option<usize> {
        while id.0 != 0 {
            let n = self.nodes.get(id.0 as usize - 1)?;
            if &*n.name == name {
                return Some(n.count as usize * 2);
            }
            id = n.parent;
        }
        None
    }
    pub fn parent(&self, id: ShapeId) -> ShapeId {
        self.nodes[id.0 as usize - 1].parent
    }
    fn insert(&mut self, parent: ShapeId, name: Arc<[u8]>, count: usize) -> ShapeId {
        let id = ShapeId(self.nodes.len() as u32 + 1);
        self.charge += 96 + name.len();
        self.edges.insert((parent, name.clone()), id);
        self.nodes.push(Node {
            parent,
            name,
            count: count as u8 + 1,
        });
        id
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
                cap.saturating_sub(t.charge) >= 96usize.saturating_add(bytes.len()),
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
            t.insert(parent, name, count);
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
                    let exact_js_vm_api::bytecode::Constant::String(bytes) =
                        &p.0.constants[k as usize]
                    else {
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
        while id.0 != 0 {
            let node = &self.nodes[id.0 as usize - 1];
            out.push(node.name.clone());
            id = node.parent
        }
        out.reverse();
        out
    }
}
impl Realm {
    pub(crate) fn transition(&mut self, parent: ShapeId, name: &[u8]) -> Run<ShapeId> {
        let Some(count) = self.state.shapes.count(parent) else {
            return Ok(DICTIONARY);
        };
        let key: Arc<[u8]> = name.into();
        if let Some(&id) = self.state.shapes.edges.get(&(parent, key.clone())) {
            return Ok(id);
        }
        if count >= 64 || self.state.shapes.nodes.len() + 1 >= CAP {
            return Ok(DICTIONARY);
        }
        self.reserve(96 + name.len())?;
        Ok(self.state.shapes.insert(parent, key, count))
    }
    pub(crate) fn object_shape(&self, obj: V) -> Run<ShapeId> {
        let id = self
            .word(obj, K::Object, 0)?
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
            let bytes = self.state.heap.bytes(self.roots[index])?.to_vec();
            if shape != DICTIONARY && self.state.shapes.slot(shape, &bytes).is_some() {
                return Err(Refusal::new("Shape", "duplicate record field").into());
            }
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
    pub(super) fn slot_value(&self, obj: V, slot: usize) -> Run<V> {
        let (owner, i) = self.slot_location(obj, slot)?;
        self.state
            .heap
            .words(owner)?
            .nth(i)
            .ok_or_else(heap::type_error)
    }
    pub(super) fn put_slot(&mut self, obj: V, slot: usize, value: V) -> Run<()> {
        let (owner, i) = self.slot_location(obj, slot)?;
        self.state.heap.set_word(owner, i, value)
    }
    pub(super) fn keys_in_order(&mut self, obj: V) -> Run<Vec<V>> {
        let shape = self.object_shape(obj)?;
        if shape == DICTIONARY {
            return Ok(self.state.heap.words(obj)?.skip(1).step_by(2).collect());
        }
        let mut out = Vec::new();
        for name in self.state.shapes.names(shape) {
            let key = self.text(&name)?;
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
    pub(super) fn pairs(&mut self, obj: V) -> Run<Vec<V>> {
        let keys = self.keys_in_order(obj)?;
        let mut pairs = Vec::with_capacity(keys.len() * 2);
        for (i, key) in keys.into_iter().enumerate() {
            pairs.extend([key, self.slot_value(obj, 2 * i + 2)?]);
        }
        Ok(pairs)
    }
}
