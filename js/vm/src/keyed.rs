//! Computed-key reads a realm remembers.
//!
//! A computed read of a string or symbol on an ordinary object or instance
//! takes the general path's walk and pays its fuel. When that walk made no
//! reservation, found the key on no record view (whose field the walk's
//! fuel imports once) and visited only ordinary objects and instances, the receiver's
//! storage shaped and every later one a prototype the epoch guards (as a read
//! site's entry requires), the realm remembers, by the receiver's shape and
//! the key (a string's atom or a symbol's value word; a string no shape
//! names, which has no atom, only in the run loop's table), where the walk found
//! the key (an own slot, a prototype's slot, or nowhere) and the fuel it
//! spent. A later read of that key on a receiver of that shape spends the
//! fuel and reads the slot, an own slot by the shape alone, an inherited
//! slot or an absence while the receiver's prototype is the recorded one and
//! the epoch holds. The conversion of the key, with its reservation, is made
//! as before. The table is the realm's alone, 512 entries made at first use,
//! never in an image, and emptied whenever the collector retires shape nodes,
//! the only time a shape's or an atom's identity is reused (a symbol a shape
//! names lives while the shape does), and when the epoch wraps.
//!
//! The run loop answers the same reads, and `in`, from a second table of the
//! same entries by the receiver storage's shape and the key's value word
//! (`Keyed::word`), when the conversion's root reservation could not collect.
use super::*;
use shape::{ShapeId, DICTIONARY};

#[derive(Clone, Copy)]
pub(crate) struct Entry {
    shape: u32,
    key: u64,
    /// The receiver's prototype, or `UNDEFINED` for an own slot.
    pub(crate) proto: V,
    /// The holder's storage, or `NULL` for an absence.
    pub(crate) owner: V,
    pub(crate) offset: usize,
    pub(crate) fuel: u64,
    pub(crate) epoch: u32,
}

const ENTRIES: usize = 512;
const EMPTY: Entry = Entry {
    shape: u32::MAX,
    key: 0,
    proto: V::UNDEFINED,
    owner: V::NULL,
    offset: 0,
    fuel: 0,
    epoch: 0,
};

/// An entry by the key's value word, for the run loop, which neither hashes
/// a string's bytes nor reads its atom, stamped with the string generation
/// it was made in. A value word names one record only while no collection
/// runs, and every collection advances the string generation, so an entry
/// made before one never matches after it.
#[derive(Clone, Copy)]
struct WordEntry {
    word: u64,
    generation: u64,
    entry: Entry,
}

const WORD_EMPTY: WordEntry = WordEntry {
    word: 0,
    generation: 0,
    entry: EMPTY,
};

/// The storages of the prototypes a receiver's kind reaches first (the
/// array, map and set prototypes) that remembered reads rely on though they
/// carry no prototype cell: a change to one advances the epoch as a cell's
/// does (`Realm::changed`). The list is the realm's alone, never in an
/// image, and emptied with the tables; every entry relying on it was made
/// under an epoch that has advanced by then.
const GUARDS: usize = 8;

/// A computed store that added a key: by the receiver's shape and the key's
/// value word, the receiver's prototype, the epoch, and the fuel the general
/// path's walk spent before its store. Every collection advances the epoch
/// before it frees a record, so the key's word names the same string while
/// the epoch holds.
#[derive(Clone, Copy)]
struct AddEntry {
    shape: u32,
    word: u64,
    proto: V,
    epoch: u32,
    fuel: u64,
}

const ADD_EMPTY: AddEntry = AddEntry {
    shape: u32::MAX,
    word: 0,
    proto: V::UNDEFINED,
    epoch: 0,
    fuel: 0,
};

#[derive(Default)]
pub(crate) struct Keyed(
    Box<[Entry]>,
    Box<[WordEntry]>,
    [Option<V>; GUARDS],
    Box<[AddEntry]>,
);

impl Keyed {
    fn place(shape: u32, key: u64) -> usize {
        let word = (u64::from(shape) << 40) ^ key;
        (word.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - ENTRIES.trailing_zeros())) as usize
    }
    fn get(&self, shape: u32, key: u64) -> Option<Entry> {
        let entry = *self.0.get(Self::place(shape, key))?;
        (entry.shape == shape && entry.key == key).then_some(entry)
    }
    fn put(&mut self, entry: Entry) {
        if self.0.is_empty() {
            self.0 = vec![EMPTY; ENTRIES].into_boxed_slice();
        }
        self.0[Self::place(entry.shape, entry.key)] = entry;
    }
    /// Forgets every read: shape or atom identities are about to be reused.
    pub(crate) fn clear(&mut self) {
        self.0.fill(EMPTY);
        self.1.fill(WORD_EMPTY);
        self.2 = [None; GUARDS];
        self.3.fill(ADD_EMPTY);
    }
    fn put_add(&mut self, entry: AddEntry) {
        if self.3.is_empty() {
            self.3 = vec![ADD_EMPTY; ENTRIES].into_boxed_slice();
        }
        self.3[Self::place(entry.shape, entry.word)] = entry;
    }
    /// Whether a change to `storage` must advance the epoch.
    #[inline]
    pub(crate) fn guards(&self, storage: V) -> bool {
        self.2[0].is_some() && self.2.contains(&Some(storage))
    }
    /// Guards `storage` from now on, if the list has room.
    pub(crate) fn guard(&mut self, storage: V) -> bool {
        if self.guards(storage) {
            return true;
        }
        let Some(free) = self.2.iter_mut().find(|slot| slot.is_none()) else {
            return false;
        };
        *free = Some(storage);
        true
    }
    fn put_word(&mut self, word: u64, generation: u64, entry: Entry) {
        if self.1.is_empty() {
            self.1 = vec![WORD_EMPTY; ENTRIES].into_boxed_slice();
        }
        self.1[Self::place(entry.shape, word)] = WordEntry {
            word,
            generation,
            entry,
        };
    }
    /// The run loop's entry for a key's value word `word` on a receiver
    /// whose storage has the shape `shape`, made in the string generation
    /// `generation`.
    #[inline]
    pub(crate) fn word(&self, shape: u32, word: u64, generation: u64) -> Option<Entry> {
        let found = self.1.get(Self::place(shape, word))?;
        (found.entry.shape == shape && found.word == word && found.generation == generation)
            .then_some(found.entry)
    }
}

impl Realm {
    /// A computed key's identity: a symbol's value word, or a string's atom.
    fn keyed_id(&self, key: V) -> Option<u64> {
        if key.handle_id(K::Symbol).is_some() {
            return Some(key.bits());
        }
        // The seeded general path checks the key's kind before its bytes.
        if self.seeded(counts::Seed::KeyBytes) {
            self.kind(key, K::String).ok()?;
        }
        let bytes = self.state.heap.optional_record_bytes(key, K::String)?;
        self.state.shapes.atom(bytes).map(u64::from)
    }

    /// The receiver's storage and its shape, if `obj` is an ordinary object or
    /// instance whose storage is shaped.
    fn keyed_receiver(&self, obj: V) -> Run<Option<(V, ShapeId)>> {
        if !matches!(obj.reference(), Some((K::Object | K::Instance, _))) {
            return Ok(None);
        }
        let own = self.own_object(obj)?;
        if !self.kind_matches(own, K::Object) {
            return Ok(None);
        }
        let shape = self.object_shape(own)?;
        Ok((shape != DICTIONARY).then_some((own, shape)))
    }

    /// Where a remembered read of `key` on `obj` finds it, having spent what
    /// the walk spent: the holder's storage and slot, or `ic::ABSENT`.
    pub(super) fn keyed_slot(&mut self, obj: V, key: V) -> Run<Option<(V, usize)>> {
        if self.seeded(counts::Seed::KeyedWalk) {
            return Ok(None);
        }
        let Some(id) = self.keyed_id(key) else {
            return Ok(None);
        };
        let Some((own, shape)) = self.keyed_receiver(obj)? else {
            return Ok(None);
        };
        let Some(entry) = self.keyed.get(shape.0, id) else {
            return Ok(None);
        };
        let owner = if entry.proto == V::UNDEFINED {
            own
        } else {
            let unguarded = self.seeded(counts::Seed::KeyedUnguarded);
            if self.proto_of(obj)? != entry.proto
                || (entry.epoch != self.feedback.epoch && !unguarded)
            {
                return Ok(None);
            }
            entry.owner
        };
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.keyed_hits, 1);
        debit(&mut self.remaining, &mut self.state.fuel, entry.fuel)?;
        self.remember_word(key, entry);
        Ok(Some(if owner == V::NULL {
            (V::NULL, ic::ABSENT)
        } else {
            (owner, entry.offset)
        }))
    }

    /// After the general path's walk read a symbol `key` on an array with no
    /// attribute row (it has no own symbol key, and its prototype is the
    /// array prototype, fixed once made), remembers it by the array kind for
    /// the run loop when the walk passed only prototypes the epoch guards.
    pub(super) fn remember_array_keyed(
        &mut self,
        obj: V,
        key: V,
        fuel: u64,
        reservations: u64,
        found: bool,
        place: Option<(V, usize)>,
    ) -> Run<()> {
        let Some(id) = obj.handle_id(K::Array) else {
            return Ok(());
        };
        if reservations != self.reservations
            || key.handle_id(K::Symbol).is_none()
            || self.state.attributes.contains_key(&id)
            || self.seeded(counts::Seed::KeyedWalk)
            || self.seeded(counts::Seed::KindReads)
            || (found && place.is_none())
        {
            return Ok(());
        }
        let Some((proto, owner, validity)) = self.kind_holder(obj, found, place, reservations)?
        else {
            return Ok(());
        };
        let entry = Entry {
            shape: ic::KIND_SHAPE | K::Array as u32,
            key: key.bits(),
            proto,
            owner,
            offset: place.map_or(0, |(_, offset)| offset),
            fuel,
            epoch: (validity >> 32) as u32,
        };
        self.remember_word(key, entry);
        Ok(())
    }

    fn remember_entry(&mut self, key: V, atom: bool, entry: Entry) {
        if atom {
            self.keyed.put(entry);
        }
        self.remember_word(key, entry);
    }

    /// Remembers an entry by the value word of `key` for the run loop.
    fn remember_word(&mut self, key: V, entry: Entry) {
        if self.seeded(counts::Seed::KeyedWords) {
            return;
        }
        let generation = self.string_generation;
        self.keyed.put_word(key.bits(), generation, entry);
    }

    /// `key in obj` on an ordinary object or instance: the walk
    /// `has_property` takes, remembered as a computed read's is, since a
    /// read and `in` walk alike and spend alike.
    pub(super) fn keyed_has(&mut self, obj: V, key: V, host: &mut dyn Host) -> Run<bool> {
        use internal_methods::Lookup;
        if let Some((owner, offset)) = self.keyed_slot(obj, key)? {
            if offset == ic::ABSENT {
                return Ok(false);
            }
            // The walk reads the slot it finds: a record view's field is
            // imported, with its fuel, at its first read.
            if self.is_view(owner) {
                self.slot_value(owner, offset)?;
            }
            return Ok(true);
        }
        let before = self.remaining;
        let reservations = self.reservations;
        let (found, _, place) = self.lookup_walk::<false>(obj, seam::Key::Word(key))?;
        match found {
            Lookup::Ordinary(value) => {
                let place = match (value, place) {
                    (None, _) => Some(None),
                    (Some(_), Some(place)) => Some(Some(place)),
                    // Found other than in an ordinary slot.
                    (Some(_), None) => None,
                };
                if let Some(place) = place {
                    let fuel = before - self.remaining;
                    self.remember_keyed(obj, key, fuel, reservations, place)?;
                }
                Ok(value.is_some())
            }
            Lookup::Exotic(proxy) => {
                let key = self.key_value(seam::Key::Word(key))?;
                // Seeded: the trap is called twice.
                #[cfg(test)]
                if self.loop_seed == 1 {
                    self.proxy_has(proxy, key, host)?;
                }
                self.proxy_has(proxy, key, host)
            }
            Lookup::Namespace(namespace) => Ok(self
                .namespace_find(namespace, seam::Key::Word(key))?
                .is_some()),
        }
    }

    /// A computed store of a string or symbol key on an ordinary object, as
    /// `dispatch_assignment` makes it; when its walk passed a chain of
    /// prototypes the epoch guards without finding the key and made no
    /// reservation, and the store added it, the realm remembers the walk's
    /// fuel (`Realm::add_hit`).
    pub(super) fn keyed_store(&mut self, obj: V, key: V, value: V, host: &mut dyn Host) -> Run<()> {
        let watch = self.add_watch(obj);
        let (fuel, reservations) = (self.remaining, self.reservations);
        let mut walked = None;
        if let Some(setter) = self.prepare_assignment(obj, key, value, host, &mut walked)? {
            self.dispatch_call(setter, obj, vec![value], false, call::DISCARD, host)?;
            return Ok(());
        }
        if let (Some(shape), Some((end, made))) = (watch, walked) {
            if made == reservations {
                self.remember_add(obj, key, shape, fuel - end)?;
            }
        }
        Ok(())
    }

    /// The receiver's shape, if an add to it could be remembered: an
    /// ordinary object, not `Object.prototype`, with no attribute row (so
    /// extensible, its prototype `Object.prototype`, and no cell) or record
    /// view, and shaped.
    fn add_watch(&self, obj: V) -> Option<ShapeId> {
        let id = obj.handle_id(K::Object)?;
        if obj == self.state.object_proto
            || self.seeded(counts::Seed::KeyedAdds)
            || self.state.attributes.contains_key(&id)
            || (!self.state.views.is_empty() && self.state.views.contains_key(&id))
        {
            return None;
        }
        let shape = self.object_shape(obj).ok()?;
        (shape != DICTIONARY).then_some(shape)
    }

    /// Remembers an add of `key` to a receiver of `shape` whose walk spent
    /// `fuel`, when every object past the receiver is a prototype the epoch
    /// guards, so a key added to any of them advances it.
    fn remember_add(&mut self, obj: V, key: V, shape: ShapeId, fuel: u64) -> Run<()> {
        let proto = self.proto_of(obj)?;
        let mut current = proto;
        for _ in 0..8 {
            if current == V::NULL {
                let entry = AddEntry {
                    shape: shape.0,
                    word: key.bits(),
                    proto,
                    epoch: self.feedback.epoch,
                    fuel,
                };
                self.keyed.put_add(entry);
                return Ok(());
            }
            if !matches!(current.reference(), Some((K::Object | K::Instance, _))) {
                return Ok(());
            }
            let storage = self.own_object(current)?;
            if !self.kind_matches(storage, K::Object)
                || !(storage == self.state.object_proto || self.has_cell(storage))
            {
                return Ok(());
            }
            current = self.proto_of(current)?;
        }
        Ok(())
    }

    /// A computed store (`SetElem`) the realm remembers as an add, made
    /// where the run loop ends: when the receiver has the remembered shape
    /// and prototype, the epoch holds and the root
    /// the general path reserves for the key could not collect, the key is
    /// absent from the receiver's prototypes as the walk found it, so the
    /// store spends the walk's fuel and stores as the general path's store
    /// does, its own lookup on the receiver paid.
    pub(crate) fn add_hit(&mut self, word: dispatch::Word, base: usize) -> Run<bool> {
        use exact_js_vm_api::bytecode::Op;
        let Some([a, b, c, _]) = word.packed_operands(Op::SetElem) else {
            return Ok(false);
        };
        let (obj, key, value) = (
            self.regs[base + a as usize],
            self.regs[base + b as usize],
            self.regs[base + c as usize],
        );
        if self.keyed.3.is_empty() || !matches!(key.reference(), Some((K::String | K::Symbol, _))) {
            return Ok(false);
        }
        let Some(shape) = self.add_watch(obj) else {
            return Ok(false);
        };
        let entry = self.keyed.3[Keyed::place(shape.0, key.bits())];
        if entry.shape != shape.0
            || entry.word != key.bits()
            || entry.epoch != self.feedback.epoch
            || entry.proto != self.proto_of(obj)?
            || !self.root_room()
        {
            return Ok(false);
        }
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.keyed_hits, 1);
        // The general path roots the converted key, then walks, then stores
        // with the key's root charged. `root_room` showed that reserving the
        // root collects nothing, so the root is held without asking again.
        let scratch = self.roots.len();
        self.roots.push(key);
        // Seeded: a symbol's root is dropped.
        #[cfg(test)]
        if self.loop_seed == 2 && key.handle_id(K::Symbol).is_some() {
            self.roots.truncate(scratch);
        }
        let stored = self
            .spend(entry.fuel)
            .and_then(|()| self.store_property(obj, key, value));
        self.roots.truncate(scratch);
        stored.map(|()| true)
    }

    /// Whether the root the general path reserves for a converted key
    /// could not collect.
    pub(crate) fn root_room(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.gc_stress {
            return false;
        }
        self.charged()
            .checked_add(8)
            .is_some_and(|v| v <= self.state.limits.heap_bytes && v as u64 <= self.state.threshold)
    }

    /// Whether a record view backs `storage`: its fields are imported at
    /// their first read, which a walk's fuel includes once, so a read that
    /// finds its key there is not remembered.
    fn is_view(&self, storage: V) -> bool {
        !self.state.views.is_empty()
            && storage
                .reference()
                .is_some_and(|(_, id)| self.state.views.contains_key(&id))
    }

    /// After the general path's walk read `key` on `obj`, spending `fuel` and
    /// making no reservation if `reservations` is unchanged, remembers where
    /// it found it (`place`: the storage and slot the walk handed back, or
    /// none for an absence) when every object it visited is eligible. It
    /// reads no holder's keys again.
    pub(super) fn remember_keyed(
        &mut self,
        obj: V,
        key: V,
        fuel: u64,
        reservations: u64,
        place: Option<(V, usize)>,
    ) -> Run<()> {
        if reservations != self.reservations || self.seeded(counts::Seed::KeyedWalk) {
            return Ok(());
        }
        // A key no shape names has no atom: the run loop's table, which
        // needs none, alone remembers it.
        let id = self.keyed_id(key);
        let Some((own, shape)) = self.keyed_receiver(obj)? else {
            return Ok(());
        };
        let entry = |proto: V, owner: V, offset: usize, epoch: u32| Entry {
            shape: shape.0,
            key: id.unwrap_or(u64::MAX),
            proto,
            owner,
            offset,
            fuel,
            epoch,
        };
        let found = |storage: V| place.filter(|&(holder, _)| holder == storage);
        if let Some((_, offset)) = found(own) {
            if !self.is_view(own) {
                self.remember_entry(key, id.is_some(), entry(V::UNDEFINED, V::NULL, offset, 0));
            }
            return Ok(());
        }
        // The walk passed the receiver, so it resolved the receiver's
        // prototype: resolving it here makes nothing the walk did not.
        let proto = self.proto_of(obj)?;
        if self.resolved_proto(obj)? != proto || reservations != self.reservations {
            return Ok(());
        }
        // Past the receiver every object must be a prototype the epoch
        // guards, the receiver's own prototype first.
        if self.prototype_epoch(proto).is_none() {
            return Ok(());
        }
        let mut current = proto;
        for _ in 0..8 {
            if current == V::NULL {
                // The walk found the key where this one did not look.
                if place.is_some() {
                    return Ok(());
                }
                let epoch = self.feedback.epoch;
                self.remember_entry(key, id.is_some(), entry(proto, V::NULL, 0, epoch));
                return Ok(());
            }
            if !matches!(current.reference(), Some((K::Object | K::Instance, _))) {
                return Ok(());
            }
            let storage = self.own_object(current)?;
            if !self.kind_matches(storage, K::Object)
                || !(storage == self.state.object_proto || self.has_cell(storage))
            {
                return Ok(());
            }
            if let Some((_, offset)) = found(storage) {
                if !self.is_view(storage) {
                    let epoch = self.feedback.epoch;
                    self.remember_entry(key, id.is_some(), entry(proto, storage, offset, epoch));
                }
                return Ok(());
            }
            // The step the walk took; the prototypes exist, so it makes nothing.
            current = self.resolved_proto(current)?;
            if reservations != self.reservations {
                return Ok(());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry through a prototype is valid while the epoch it recorded
    /// holds; when the epoch wraps, every entry recorded at an earlier turn
    /// of it is forgotten, so none can match again.
    #[test]
    fn the_epoch_wrapping_forgets_every_remembered_computed_read() {
        let mut realm = Realm::new(Default::default(), Default::default());
        let entry = Entry {
            shape: 1,
            key: 7,
            proto: V::NULL,
            owner: V::NULL,
            offset: 0,
            fuel: 1,
            epoch: 0,
        };
        realm.keyed.put(entry);
        realm.feedback.epoch = u32::MAX;
        realm.invalidate_prototypes();
        assert_eq!(realm.feedback.epoch, 0);
        assert!(realm.keyed.get(1, 7).is_none());
    }

    /// The run loop's entry for a key's value word answers only in the
    /// string generation it was made in, since after a collection the word
    /// may name another string, and a collection advances the generation.
    #[test]
    fn a_word_entry_answers_only_in_its_string_generation() {
        let mut realm = Realm::new(Default::default(), Default::default());
        let entry = Entry {
            shape: 3,
            key: u64::MAX,
            proto: V::UNDEFINED,
            owner: V::NULL,
            offset: 2,
            fuel: 3,
            epoch: 0,
        };
        let generation = realm.string_generation;
        realm.keyed.put_word(9, generation, entry);
        assert_eq!(realm.keyed.word(3, 9, generation).map(|e| e.fuel), Some(3));
        assert!(realm.keyed.word(3, 9, generation + 1).is_none());
        assert!(realm.keyed.word(4, 9, generation).is_none());
        realm.collect().unwrap();
        assert!(realm.string_generation > generation);
        assert!(realm.keyed.word(3, 9, realm.string_generation).is_none());
        realm.keyed.put_word(9, realm.string_generation, entry);
        realm.invalidate_prototypes();
        realm.feedback.epoch = u32::MAX;
        realm.invalidate_prototypes();
        assert!(realm.keyed.word(3, 9, realm.string_generation).is_none());
    }
}
