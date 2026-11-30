//! Computed-key reads a realm remembers.
//!
//! A computed read of a string or symbol on an ordinary object or instance
//! takes the general path's walk and pays its fuel. When that walk made no
//! reservation, found the key on no record view (whose field the walk's
//! fuel imports once) and visited only ordinary objects and instances, the receiver's
//! storage shaped and every later one a prototype the epoch guards (as a read
//! site's entry requires), the realm remembers, by the receiver's shape and
//! the key (a string's atom or a symbol's value word), where the walk found
//! the key (an own slot, a prototype's slot, or nowhere) and the fuel it
//! spent. A later read of that key on a receiver of that shape spends the
//! fuel and reads the slot, an own slot by the shape alone, an inherited
//! slot or an absence while the receiver's prototype is the recorded one and
//! the epoch holds. The conversion of the key, with its reservation, is made
//! as before. The table is the realm's alone, 512 entries made at first use,
//! never in an image, and emptied whenever the collector retires shape nodes,
//! the only time a shape's or an atom's identity is reused (a symbol a shape
//! names lives while the shape does), and when the epoch wraps.
use super::*;
use shape::{ShapeId, DICTIONARY};

#[derive(Clone, Copy)]
struct Entry {
    shape: u32,
    key: u64,
    /// The receiver's prototype, or `UNDEFINED` for an own slot.
    proto: V,
    /// The holder's storage, or `NULL` for an absence.
    owner: V,
    offset: usize,
    fuel: u64,
    epoch: u32,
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

#[derive(Default)]
pub(crate) struct Keyed {
    walks: Box<[Entry]>,
    own: [Option<OwnKey>; 16],
}

#[derive(Clone, Copy)]
pub(super) struct OwnKey {
    key: V,
    generation: u64,
    pub(super) shape: V,
    pub(super) index: usize,
    pub(super) fuel: u64,
}

impl Keyed {
    fn place(shape: u32, key: u64) -> usize {
        let word = (u64::from(shape) << 40) ^ key;
        (word.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - ENTRIES.trailing_zeros())) as usize
    }
    fn get(&self, shape: u32, key: u64) -> Option<Entry> {
        let entry = *self.walks.get(Self::place(shape, key))?;
        (entry.shape == shape && entry.key == key).then_some(entry)
    }
    fn put(&mut self, entry: Entry) {
        if self.walks.is_empty() {
            self.walks = vec![EMPTY; ENTRIES].into_boxed_slice();
        }
        self.walks[Self::place(entry.shape, entry.key)] = entry;
    }
    fn remember_own(&mut self, key: V, generation: u64, shape: u32, offset: usize, fuel: u64) {
        if offset / 2 <= shape::INLINE {
            self.own[(key.bits() as usize) & 15] = Some(OwnKey {
                key,
                generation,
                shape: V::number(f64::from(shape)),
                index: offset / 2,
                fuel,
            });
        }
    }

    #[inline(always)]
    pub(super) fn own(&self, key: V, generation: u64) -> Option<OwnKey> {
        self.own[(key.bits() as usize) & 15].filter(|e| e.key == key && e.generation == generation)
    }
    /// Forgets every read: shape or atom identities are about to be reused.
    pub(crate) fn clear(&mut self) {
        self.walks.fill(EMPTY);
        self.own.fill(None);
    }
}

impl Realm {
    pub(super) fn remember_present(
        &mut self,
        object: V,
        key: V,
        owner: V,
        offset: usize,
        fuel: u64,
    ) {
        // A later computed read can reuse this slot. Its admission must not
        // install the realm's prototype or import a view field.
        if self.state.object_proto == V::NULL
            || offset / 2 > shape::INLINE
            || object != owner
            || self.is_view(owner)
            || object.handle_id(K::Object).is_none()
            || (key.handle_id(K::String).is_none() && key.handle_id(K::Symbol).is_none())
        {
            return;
        }
        let Ok(shape) = self.object_shape(owner) else {
            return;
        };
        if shape == DICTIONARY {
            return;
        }
        self.keyed
            .remember_own(key, self.string_generation, shape.0, offset, fuel);
    }

    /// A computed key's identity: a symbol's value word, or a string's atom.
    fn keyed_id(&self, key: V) -> Option<u64> {
        if key.handle_id(K::Symbol).is_some() {
            return Some(key.bits());
        }
        // The seeded general path checks the key's kind before its bytes.
        if self.seeded(counts::Seed::KeyBytes) {
            self.kind(key, K::String).ok()?;
        }
        let bytes = self.state.heap.try_record_bytes(key, K::String)?;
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
            self.keyed.remember_own(
                key,
                self.string_generation,
                entry.shape,
                entry.offset,
                entry.fuel,
            );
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
        Ok(Some(if owner == V::NULL {
            (V::NULL, ic::ABSENT)
        } else {
            (owner, entry.offset)
        }))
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
        let Some(id) = self.keyed_id(key) else {
            return Ok(());
        };
        let Some((own, shape)) = self.keyed_receiver(obj)? else {
            return Ok(());
        };
        let proto = self.proto_of(obj)?;
        if self.resolved_proto(obj)? != proto || reservations != self.reservations {
            return Ok(());
        }
        let entry = |proto: V, owner: V, offset: usize, epoch: u32| Entry {
            shape: shape.0,
            key: id,
            proto,
            owner,
            offset,
            fuel,
            epoch,
        };
        let found = |storage: V| place.filter(|&(holder, _)| holder == storage);
        if let Some((_, offset)) = found(own) {
            if !self.is_view(own) {
                let entry = entry(V::UNDEFINED, V::NULL, offset, 0);
                self.keyed.put(entry);
                self.keyed.remember_own(
                    key,
                    self.string_generation,
                    entry.shape,
                    entry.offset,
                    entry.fuel,
                );
            }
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
                self.keyed.put(entry(proto, V::NULL, 0, epoch));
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
                    self.keyed.put(entry(proto, storage, offset, epoch));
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
}
