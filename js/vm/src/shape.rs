//! Shape zero is empty. Dictionary objects retain their ordered key/value slots.
use super::*;
use atoms::{Atoms, NO_ATOM};
use std::sync::Arc;
use wire::{invalid, require, Checked, Reader, WriteWire};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ShapeId(pub u32);
pub(crate) const DICTIONARY: ShapeId = ShapeId(u32::MAX);
pub(super) const INLINE: usize = 4;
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
    /// The name's atom, or `NO_ATOM` for a symbol or retired node.
    atom: u32,
    count: u8,
    /// Whether this node or an ancestor is keyed by a symbol.
    symbols: bool,
}
/// Transitions by a name longer than `atoms::LONGEST`, by parent, each
/// parent's in order of length and then bytes. A probe compares the name in
/// place with the names of its length it passes, and builds no key; the only
/// copy of a long name is the one a new node retains. Neither is paid for,
/// as the base pays for neither (LLP 1189, awaited under the next fuel
/// schedule).
#[derive(Default, Clone)]
struct LongEdges {
    by_parent: BTreeMap<ShapeId, Vec<(Arc<[u8]>, ShapeId)>>,
    /// Development only: the bytes of long names compared and copied.
    #[cfg(debug_assertions)]
    work: std::cell::Cell<LongNameWork>,
}
/// Development only: what the transitions by long names did unpaid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LongNameWork {
    /// Bytes compared by probes of the long-name edges.
    pub compared: u64,
    /// Bytes copied, the retained name of each new node among them.
    pub copied: u64,
    /// The base's own unpaid work, which this path does no more of: for
    /// each transition by a long name, its length (the copy a new node
    /// retains, or the comparison that finds the edge).
    pub awaited: u64,
}
impl LongEdges {
    #[cfg(debug_assertions)]
    fn count(&self, f: impl FnOnce(&mut LongNameWork)) {
        let mut work = self.work.get();
        f(&mut work);
        self.work.set(work);
    }
    /// Where `name` is or would be among `list`, comparing in place.
    fn search(&self, list: &[(Arc<[u8]>, ShapeId)], name: &[u8]) -> Result<usize, usize> {
        list.binary_search_by(|(own, _)| {
            own.len().cmp(&name.len()).then_with(|| {
                let same = own.iter().zip(name).take_while(|(a, b)| a == b).count();
                #[cfg(debug_assertions)]
                self.count(|w| w.compared += (same + 1).min(name.len()) as u64);
                own.get(same).cmp(&name.get(same))
            })
        })
    }
    fn get(&self, parent: ShapeId, name: &[u8]) -> Option<ShapeId> {
        let list = self.by_parent.get(&parent)?;
        self.search(list, name).ok().map(|at| list[at].1)
    }
    fn insert(&mut self, parent: ShapeId, name: Arc<[u8]>, id: ShapeId) {
        let list = self.by_parent.remove(&parent).unwrap_or_default();
        let mut list = list;
        match self.search(&list, &name) {
            Ok(at) => list[at].1 = id,
            Err(at) => list.insert(at, (name, id)),
        }
        self.by_parent.insert(parent, list);
    }
    fn remove(&mut self, parent: ShapeId, name: &[u8]) {
        let Some(mut list) = self.by_parent.remove(&parent) else {
            return;
        };
        if let Ok(at) = self.search(&list, name) {
            list.remove(at);
        }
        if !list.is_empty() {
            self.by_parent.insert(parent, list);
        }
    }
}
#[derive(Default, Clone)]
pub(crate) struct Shapes {
    nodes: Vec<Node>,
    /// Name transitions, by parent and the name's atom.
    edges: atoms::Map<(ShapeId, u32), ShapeId>,
    /// Symbol transitions, by parent and the symbol's value word.
    symbol_edges: BTreeMap<(ShapeId, u64), ShapeId>,
    /// Transitions by a name longer than `atoms::LONGEST`.
    long_edges: LongEdges,
    atoms: Atoms,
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

    /// The slot of `name` in shape `id`, `atom` its atom if a live node
    /// names it, walking from the newest key and paying what comparing the
    /// names' bytes pays: a unit a node, and a name of the same length its
    /// length, compared by atom unless it has none (`atoms::LONGEST`).
    pub(super) fn name_slot(
        &self,
        mut id: ShapeId,
        name: &[u8],
        atom: Option<u32>,
        meter: &mut work::Meter<'_>,
    ) -> Run<Option<usize>> {
        while let Some(n) = self.node(id) {
            meter.pay(1)?;
            if let ShapeKey::Name(candidate) = &n.key {
                if candidate.len() == name.len() {
                    let found = if name.is_empty() {
                        true
                    } else if name.len() <= atoms::LONGEST {
                        meter.pay(name.len())?;
                        atom == Some(n.atom)
                    } else {
                        meter.equal_bytes(candidate, name)?
                    };
                    if found {
                        return Ok(Some(n.count as usize * 2));
                    }
                }
            }
            id = n.parent;
        }
        Ok(None)
    }
    pub(crate) fn find_name_slot_unmetered(&self, mut id: ShapeId, name: &[u8]) -> Option<usize> {
        while let Some(n) = self.node(id) {
            if let ShapeKey::Name(candidate) = &n.key {
                if candidate.as_ref() == name {
                    return Some(n.count as usize * 2);
                }
            }
            id = n.parent;
        }
        None
    }
    /// The atom of `name`, if a live node names it.
    #[inline]
    pub(super) fn atom(&self, name: &[u8]) -> Option<u32> {
        self.atoms.get(name)
    }
    /// Development only: the bytes of the names looked up for an atom.
    #[cfg(debug_assertions)]
    pub(super) fn hashed_bytes(&self) -> u64 {
        self.atoms.hashed.get()
    }
    /// Development only: what transitions by long names did unpaid.
    #[cfg(debug_assertions)]
    pub(super) fn long_name_work(&self) -> LongNameWork {
        self.long_edges.work.get()
    }
    /// The transition from `parent` by `name`.
    pub(super) fn name_edge(&self, parent: ShapeId, name: &[u8]) -> Option<ShapeId> {
        if name.len() > atoms::LONGEST {
            return self.long_edges.get(parent, name);
        }
        let atom = self.atoms.get(name)?;
        self.edges.get(&(parent, atom)).copied()
    }
    fn edge(&self, parent: ShapeId, key: &ShapeKey) -> Option<ShapeId> {
        match key {
            ShapeKey::Name(name) => self.name_edge(parent, name),
            ShapeKey::Symbol(bits) => self.symbol_edges.get(&(parent, *bits)).copied(),
            ShapeKey::Retired => None,
        }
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
                atom: NO_ATOM,
                count: 0,
                symbols: false,
            }
        } else {
            let atom = match &key {
                ShapeKey::Name(name) => {
                    let atom = self.atoms.hold(name);
                    if atom == NO_ATOM {
                        self.long_edges.insert(parent, Arc::clone(name), id);
                    } else {
                        self.edges.insert((parent, atom), id);
                    }
                    atom
                }
                ShapeKey::Symbol(bits) => {
                    self.symbol_edges.insert((parent, *bits), id);
                    NO_ATOM
                }
                ShapeKey::Retired => NO_ATOM,
            };
            let symbols = matches!(key, ShapeKey::Symbol(_)) || self.has_symbols(parent);
            if symbols {
                ordered_insert(&mut self.bearing, id.0);
            }
            Node {
                parent,
                symbols,
                key,
                atom,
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
            let atom = std::mem::replace(&mut node.atom, NO_ATOM);
            node.count = 0;
            node.symbols = false;
            self.charge = self.charge.saturating_sub(key.charge().unwrap_or(0));
            match &key {
                ShapeKey::Name(name) if atom == NO_ATOM => {
                    self.long_edges.remove(parent, name);
                }
                ShapeKey::Name(name) => {
                    self.edges.remove(&(parent, atom));
                    self.atoms.release(name, atom);
                }
                ShapeKey::Symbol(bits) => {
                    self.symbol_edges.remove(&(parent, *bits));
                }
                ShapeKey::Retired => {}
            }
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
        if let Some(id) = self.name_edge(parent, key) {
            return Ok(id);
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
                count < 64 && t.edge(parent, &key).is_none() && !duplicate,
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
                    if let Some(next) = self.name_edge(id, bytes) {
                        id = next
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
    pub(super) fn shaped_slot(&mut self, shape: ShapeId, key: seam::Key<'_>) -> Run<Option<usize>> {
        // The empty shape holds nothing; its walk visits no node and pays nothing.
        if shape.0 == 0 {
            return Ok(None);
        }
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
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::NameBytes) {
            let mut meter = meter!(self);
            return self.state.shapes.find_slot(shape, |candidate| {
                meter.pay(1)?;
                match candidate {
                    ShapeKey::Name(candidate) => meter.equal_bytes(candidate, name),
                    ShapeKey::Symbol(_) | ShapeKey::Retired => Ok(false),
                }
            });
        }
        let atom = self.state.shapes.atom(name);
        let key = match atom {
            Some(atom) => Some(atom),
            None => u32::try_from(name.len())
                .ok()
                .filter(|&len| len as usize <= atoms::LONGEST)
                .map(|len| atoms::UNINTERNED | len),
        }
        .filter(|_| !self.seeded(counts::Seed::ShapeWalk));
        if let Some(key) = key {
            if let Some((slot, fuel)) = self.walks.get(shape.0, key) {
                #[cfg(debug_assertions)]
                counts::bump(&self.state.counts.remembered_walks, 1);
                #[cfg(debug_assertions)]
                if self.seeded(counts::Seed::WalkUnpaid) {
                    return Ok(slot);
                }
                debit(&mut self.remaining, &mut self.state.fuel, fuel)?;
                return Ok(slot);
            }
        }
        let before = self.state.fuel;
        #[cfg(debug_assertions)]
        if self.seeded(counts::Seed::NameUnpaid) {
            let mut meter = meter!(self);
            return self.state.shapes.find_slot(shape, |candidate| {
                meter.pay(1)?;
                Ok(matches!(candidate, ShapeKey::Name(own) if **own == *name))
            });
        }
        let mut meter = meter!(self);
        let slot = self.state.shapes.name_slot(shape, name, atom, &mut meter)?;
        if let Some(key) = key {
            self.walks.put(shape.0, key, slot, self.state.fuel - before);
        }
        Ok(slot)
    }

    pub(crate) fn transition(&mut self, parent: ShapeId, name: &[u8]) -> Run<ShapeId> {
        match self.name_transition(parent, name)? {
            Ok(next) => Ok(next),
            Err(count) => self.add_name(parent, name.into(), count),
        }
    }

    /// The transition from `parent` by the string `key`, probing the edges
    /// with its bytes in place and copying them only to make a new node.
    pub(crate) fn transition_string(&mut self, parent: ShapeId, key: V) -> Run<ShapeId> {
        let name = self.state.heap.bytes(key)?;
        match self.name_transition(parent, name)? {
            Ok(next) => Ok(next),
            Err(count) => {
                let name: Arc<[u8]> = self.state.heap.bytes(key)?.into();
                self.add_name(parent, name, count)
            }
        }
    }

    /// The existing transition from `parent` by `name`, or the dictionary,
    /// or else the parent's key count for a new node.
    fn name_transition(&self, parent: ShapeId, name: &[u8]) -> Run<Result<ShapeId, usize>> {
        #[cfg(debug_assertions)]
        if name.len() > atoms::LONGEST {
            self.state
                .shapes
                .long_edges
                .count(|w| w.awaited += name.len() as u64);
        }
        let Some(count) = self.state.shapes.count(parent) else {
            return Ok(Ok(DICTIONARY));
        };
        node_charge(name.len()).ok_or_else(oom)?;
        #[cfg(debug_assertions)]
        if name.len() > atoms::LONGEST && self.seeded(counts::Seed::LongEdgeKey) {
            let key: Arc<[u8]> = name.into();
            self.state
                .shapes
                .long_edges
                .count(|w| w.copied += key.len() as u64);
            if let Some(id) = self.state.shapes.name_edge(parent, &key) {
                return Ok(Ok(id));
            }
        }
        if let Some(id) = self.state.shapes.name_edge(parent, name) {
            return Ok(Ok(id));
        }
        if count >= 64 || !self.state.shapes.has_room(parent) {
            return Ok(Ok(DICTIONARY));
        }
        Ok(Err(count))
    }

    /// A new node from `parent` by `name`, which it retains.
    fn add_name(&mut self, parent: ShapeId, name: Arc<[u8]>, count: usize) -> Run<ShapeId> {
        #[cfg(debug_assertions)]
        if name.len() > atoms::LONGEST {
            self.state
                .shapes
                .long_edges
                .count(|w| w.copied += name.len() as u64);
        }
        let key = ShapeKey::Name(name);
        self.reserve(key.charge().ok_or_else(oom)?)?;
        let out = self.state.shapes.insert(parent, key, count);
        self.state.sync_tables_charge();
        out
    }

    pub(crate) fn transition_key(&mut self, parent: ShapeId, key: ShapeKey) -> Run<ShapeId> {
        let Some(count) = self.state.shapes.count(parent) else {
            return Ok(DICTIONARY);
        };
        let charge = key.charge().ok_or_else(oom)?;
        if let Some(id) = self.state.shapes.edge(parent, &key) {
            return Ok(id);
        }
        if count >= 64 || !self.state.shapes.has_room(parent) {
            return Ok(DICTIONARY);
        }
        self.reserve(charge)?;
        let out = self.state.shapes.insert(parent, key, count);
        self.state.sync_tables_charge();
        out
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
            shape = self.transition_string(shape, key)?;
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
    pub(super) fn pack_object(&mut self, shape: ShapeId, pairs: &[V], old: Option<V>) -> Run<V> {
        if shape == DICTIONARY {
            let mut words = Vec::with_capacity(pairs.len() + 1);
            words.push(V::number(shape.0 as f64));
            words.extend_from_slice(pairs);
            return self.record(K::Object, &words, old);
        }
        let count = pairs.len() / 2;
        let inline = count.min(INLINE);
        let mut words = [V::UNDEFINED; INLINE + 2];
        words[0] = V::number(shape.0 as f64);
        for i in 0..inline {
            words[1 + i] = pairs[2 * i + 1];
        }
        let nwords = if count > INLINE {
            let extra_len = count - INLINE;
            let overflow = if extra_len <= 64 {
                let mut extra = [V::UNDEFINED; 64];
                for i in 0..extra_len {
                    extra[i] = pairs[2 * (INLINE + i) + 1];
                }
                self.record(K::Slots, &extra[..extra_len], None)?
            } else {
                let extra = pairs
                    .iter()
                    .copied()
                    .skip(1 + 2 * INLINE)
                    .step_by(2)
                    .collect::<Vec<_>>();
                self.record(K::Slots, &extra, None)?
            };
            self.root(overflow)?;
            words[1 + INLINE] = overflow;
            INLINE + 2
        } else {
            1 + inline
        };
        self.record(K::Object, &words[..nwords], old)
    }
    /// Packs a shaped object directly from a contiguous slice of field values
    /// (without interleaved keys or temporary pair arrays).
    pub(super) fn pack_object_values(
        &mut self,
        shape: ShapeId,
        values: &[V],
        old: Option<V>,
    ) -> Run<V> {
        debug_assert_ne!(shape, DICTIONARY);
        let count = values.len();
        let inline = count.min(INLINE);
        let mut words = [V::UNDEFINED; INLINE + 2];
        words[0] = V::number(shape.0 as f64);
        words[1..1 + inline].copy_from_slice(&values[..inline]);
        let nwords = if count > INLINE {
            let overflow = self.record(K::Slots, &values[INLINE..], None)?;
            self.root(overflow)?;
            words[1 + INLINE] = overflow;
            INLINE + 2
        } else {
            1 + inline
        };
        self.record(K::Object, &words[..nwords], old)
    }
    /// Packs a newly shaped object with `count` `undefined` fields without a
    /// temporary pair vector.
    pub(super) fn pack_object_undefined(&mut self, shape: ShapeId, count: usize) -> Run<V> {
        debug_assert_ne!(shape, DICTIONARY);
        if count <= INLINE {
            let nwords = 1 + count;
            let c = heap::small_word_class(nwords);
            if self.state.heap.arena_mode {
                let alloc_bytes = if nwords == 1 {
                    heap::CLASSES[0]
                } else {
                    nwords * 8
                };
                if self.state.heap.batch_charge {
                    #[cfg(debug_assertions)]
                    let can_fast = !self.gc_stress
                        && !self.seeded(counts::Seed::ChargeOneWordShort)
                        && !self.seeded(counts::Seed::FieldBeforeCharge);
                    #[cfg(not(debug_assertions))]
                    let can_fast = true;
                    if can_fast {
                        self.reservations = self.reservations.wrapping_add(1);
                        if let Some(ptr) = self.state.heap.word_arena.try_alloc_fast(alloc_bytes) {
                            return self
                                .state
                                .heap
                                .finish_arena_fresh_object_undefined(ptr, shape.0, nwords, c);
                        }
                        return self.pack_object_undefined_arena_batch_slow(
                            shape.0,
                            nwords,
                            alloc_bytes,
                            c,
                        );
                    }
                }
                self.ensure_arena_fresh(&[], alloc_bytes)?;
                let ptr = self.state.heap.word_arena.alloc(alloc_bytes);
                return self
                    .state
                    .heap
                    .finish_arena_fresh_object_undefined(ptr, shape.0, nwords, c);
            }
            #[cfg(debug_assertions)]
            if self.seeded(counts::Seed::FieldBeforeCharge) {
                let out = self
                    .state
                    .heap
                    .put_fresh_object_undefined(shape.0, nwords, c)?;
                let keep = self.roots.len();
                self.roots.push(out);
                let res = self.ensure_fresh_class(&[], c);
                self.roots.truncate(keep);
                res?;
                return Ok(out);
            }
            self.ensure_fresh_class(&[], c)?;
            return self
                .state
                .heap
                .put_fresh_object_undefined(shape.0, nwords, c);
        }
        let mut words = [V::UNDEFINED; INLINE + 2];
        words[0] = V::number(shape.0 as f64);
        let extra_len = count - INLINE;
        let overflow = if extra_len <= 64 {
            let extra = [V::UNDEFINED; 64];
            self.record(K::Slots, &extra[..extra_len], None)?
        } else {
            let extra = vec![V::UNDEFINED; extra_len];
            self.record(K::Slots, &extra, None)?
        };
        self.root(overflow)?;
        words[1 + INLINE] = overflow;
        self.record(K::Object, &words[..INLINE + 2], None)
    }
    /// Re-packs shaped object `obj` under `next` with `value` appended as its
    /// new last field, reading existing words directly without temporary
    /// vectors.
    pub(super) fn pack_object_append(&mut self, next: ShapeId, obj: V, value: V) -> Run<V> {
        debug_assert_ne!(next, DICTIONARY);
        let bytes = self.state.heap.record_bytes(obj, K::Object)?;
        let n_obj = bytes.len() / 8;
        if n_obj == 0 {
            return Err(heap::type_error());
        }
        let mut words = [V::UNDEFINED; INLINE + 2];
        words[0] = V::number(next.0 as f64);
        if n_obj <= INLINE {
            // Existing field count is n_obj - 1 < INLINE; new value fits inline.
            for (dst, chunk) in words[1..n_obj]
                .iter_mut()
                .zip(bytes[8..n_obj * 8].chunks_exact(8))
            {
                *dst = V::word(u64::from_le_bytes(chunk.try_into().unwrap()));
            }
            words[n_obj] = value;
            return self.record(K::Object, &words[..n_obj + 1], Some(obj));
        }
        // Existing object already has all INLINE slots (n_obj == INLINE + 1 or INLINE + 2).
        for (dst, chunk) in words[1..=INLINE]
            .iter_mut()
            .zip(bytes[8..(INLINE + 1) * 8].chunks_exact(8))
        {
            *dst = V::word(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        let overflow = if n_obj == INLINE + 1 {
            self.record(K::Slots, &[value], None)?
        } else {
            let old_slots = heap::word_at(bytes, INLINE + 1)?;
            let slot_bytes = self.state.heap.record_bytes(old_slots, K::Slots)?;
            let old_extra = slot_bytes.len() / 8;
            let new_extra = old_extra + 1;
            if new_extra <= 64 {
                let mut extra = [V::UNDEFINED; 64];
                for (dst, chunk) in extra[..old_extra]
                    .iter_mut()
                    .zip(slot_bytes.chunks_exact(8))
                {
                    *dst = V::word(u64::from_le_bytes(chunk.try_into().unwrap()));
                }
                extra[old_extra] = value;
                self.record(K::Slots, &extra[..new_extra], None)?
            } else {
                let mut extra = Vec::with_capacity(new_extra);
                for chunk in slot_bytes.chunks_exact(8) {
                    extra.push(V::word(u64::from_le_bytes(chunk.try_into().unwrap())));
                }
                extra.push(value);
                self.record(K::Slots, &extra, None)?
            }
        };
        self.root(overflow)?;
        words[1 + INLINE] = overflow;
        self.record(K::Object, &words[..INLINE + 2], Some(obj))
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
            shapes.insert(ShapeId(0), ShapeKey::Name(Arc::from(&b"x"[..])), 0),
            Err(oom())
        );
        assert!(
            shapes.nodes.is_empty()
                && shapes.edges.is_empty()
                && shapes.long_edges.by_parent.is_empty()
        );
    }
}
