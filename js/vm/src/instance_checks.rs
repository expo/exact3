//! What `instanceof` found for a constructor, so a later check of the same
//! constructor reads no property again.
//!
//! The general path looks up `@@hasInstance` (the symbol in the registry,
//! then the constructor and its prototypes) and, for an object, the
//! constructor's `prototype`. A check remembers, by constructor: the
//! handler, the fuel those lookups spent, where the constructor's own
//! `prototype` slot is, and what makes each still so: the realm's prototype
//! epoch (no prototype was set or changed and no collection ran), and the
//! storage, shape word and length of the registry and of every object the
//! handler's lookup visited, the constructor's own storage first. A shape
//! word and a length fix a shaped storage's keys and their order, so the
//! lookups would visit the same keys, pay the same fuel and find the same
//! slots; a dictionary's they do not (a deletion and an addition keep its
//! length), so a check whose lookup visits a dictionary is not remembered; the
//! handler is remembered only where it was found on `Function.prototype`, past
//! the constructor, and only the realm's own `[@@hasInstance]` there (neither
//! writable nor configurable, so its value never changes); the `prototype` value is read
//! from its slot at every check, and a slot that holds an accessor (a data
//! `prototype` redefined in place) is left to the general path, which calls it. A check is remembered only when its lookups
//! made no reservation, so taking it leaves when collections run unchanged;
//! the reservations the general path makes after the lookups (rooting the
//! prototype) are still made. The table is the realm's alone, eight entries,
//! never in an image.
use super::*;
use shape::{ShapeId, ShapeKey, DICTIONARY};

/// The objects a remembered lookup visits, the constructor's own storage first.
const CHAIN: usize = 4;
const CHECKS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    storage: V,
    shape: V,
    words: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Check {
    target: V,
    epoch: u32,
    registry: Layout,
    chain: [Option<Layout>; CHAIN],
    handler: V,
    handler_fuel: u64,
    /// The constructor's own `prototype`: its slot and the fuel its lookup spent.
    prototype: Option<(usize, u64)>,
}

#[derive(Default)]
pub(crate) struct Checks(Vec<Check>);

/// What `new` found for a constructor's own `prototype`, so a later `new`
/// of the same constructor reads the slot without the lookup: its slot,
/// the fuel the lookup spent, and what keeps both so, the epoch (no
/// collection ran, so the handle names the same constructor) and the
/// constructor's own storage with its shape word and length, which fix the
/// keys the lookup walks and so its fuel. A read is remembered only where
/// the storage is shaped, the lookup made no reservation and the slot holds
/// no accessor; the slot's value is read at every `new`. Eight entries, the
/// realm's alone, never in an image.
#[derive(Clone, Copy)]
struct PrototypeRead {
    target: V,
    epoch: u32,
    own: Layout,
    slot: usize,
    fuel: u64,
}

#[derive(Default)]
pub(crate) struct PrototypeReads(Vec<PrototypeRead>);

impl PrototypeReads {
    /// Forgets every read: the epoch is about to wrap.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

impl Realm {
    /// The layout of `storage`, an ordinary object's own storage.
    fn storage_layout(&self, storage: V) -> Option<Layout> {
        let bytes = self.state.heap.record_bytes(storage, K::Object).ok()?;
        Some(Layout {
            storage,
            shape: heap::word_at(bytes, 0).ok()?,
            words: bytes.len() / 8,
        })
    }

    /// The own storage a lookup through `v` reads, without making any.
    fn storage_of(&self, v: V) -> Option<V> {
        let storage = if self.kind_matches(v, K::Closure) {
            self.function_fields(v).ok()??[0]
        } else {
            self.own_object(v).ok()?
        };
        self.kind_matches(storage, K::Object).then_some(storage)
    }

    /// Whether `storage` holds `key` (a symbol's value word), read without fuel.
    fn holds_symbol(&self, layout: &Layout, key: V) -> Option<bool> {
        let id = layout.shape.as_number()? as u32;
        if id == DICTIONARY.0 {
            let words = self.state.heap.words(layout.storage).ok()?;
            return Some(words.skip(1).step_by(2).any(|name| name == key));
        }
        let symbol = ShapeKey::Symbol(key.bits());
        self.state
            .shapes
            .find_slot(ShapeId(id), |candidate| Ok(*candidate == symbol))
            .ok()
            .map(|slot| slot.is_some())
    }

    /// A remembered check of `target` that still holds.
    pub(super) fn remembered_check(&self, target: V) -> Option<Check> {
        if self.seeded(counts::Seed::InstanceLookups) {
            return None;
        }
        let check = *self.instance_checks.0.iter().find(|c| c.target == target)?;
        let registry = self.state.globals.get(4).copied()?;
        let holds = |layout: &Layout, v: V| {
            self.storage_of(v) == Some(layout.storage)
                && self.storage_layout(layout.storage) == Some(*layout)
        };
        // The constructor's own storage is the chain's first and is read by
        // `holds` with the storage it must still be.
        (check.epoch == self.feedback.epoch
            && holds(&check.registry, registry)
            && (check
                .chain
                .iter()
                .skip(1)
                .flatten()
                .all(|layout| self.storage_layout(layout.storage) == Some(*layout))
                || self.seeded(counts::Seed::InstanceChainUnchecked))
            && check.chain[0].is_some_and(|own| holds(&own, target)))
        .then_some(check)
    }

    /// After the general path looked up `target`'s `@@hasInstance` (the
    /// registry's `symbol`) and found `handler`, spending `fuel` and making
    /// no reservation if `reservations` is unchanged, remembers it when the
    /// handler is the realm's own and every object the lookup visited is an
    /// ordinary object's storage within `CHAIN`.
    pub(super) fn remember_check(
        &mut self,
        target: V,
        symbol: V,
        handler: V,
        fuel: u64,
        reservations: u64,
    ) -> Run<()> {
        if reservations != self.reservations || self.seeded(counts::Seed::InstanceLookups) {
            return Ok(());
        }
        let ordinary = V::builtin("function-keyed", b"[Symbol.hasInstance]");
        if handler.handle_id(K::BuiltinFn).is_none()
            || Some(self.word(handler, K::BuiltinFn, 0)?) != ordinary
        {
            return Ok(());
        }
        let dictionary = V::number(f64::from(DICTIONARY.0));
        let Some(registry) = self
            .state
            .globals
            .get(4)
            .and_then(|&r| self.storage_layout(r))
            .filter(|layout| layout.shape != dictionary)
        else {
            return Ok(());
        };
        let function_proto = self.state.function_proto;
        let Some(holder) = self.storage_of(function_proto) else {
            return Ok(());
        };
        if !matches!(
            target.reference(),
            Some((K::Closure | K::Class | K::BuiltinFn, _))
        ) || self.state.object_proto == V::NULL
        {
            return Ok(());
        }
        // The constructor's own storage, then its prototypes up to the one
        // holding the handler; the constructor itself must not hold it.
        let mut chain = [None; CHAIN];
        let mut current = target;
        let mut found = false;
        for (depth, entry) in chain.iter_mut().enumerate() {
            let Some(layout) = self
                .storage_of(current)
                .and_then(|s| self.storage_layout(s))
                .filter(|layout| layout.shape != dictionary)
            else {
                return Ok(());
            };
            *entry = Some(layout);
            let holds = self.holds_symbol(&layout, symbol);
            if holds == Some(true) && depth > 0 && layout.storage == holder {
                found = true;
                break;
            }
            if holds != Some(false) {
                return Ok(());
            }
            // The step the lookup took; `Function.prototype` and
            // `Object.prototype` exist, so it makes nothing.
            current = self.resolved_proto(current)?;
            if current == V::NULL || reservations != self.reservations {
                return Ok(());
            }
        }
        if !found {
            return Ok(());
        }
        let check = Check {
            target,
            epoch: self.feedback.epoch,
            registry,
            chain,
            handler,
            handler_fuel: fuel,
            prototype: None,
        };
        let checks = &mut self.instance_checks.0;
        checks.retain(|c| c.target != target);
        if checks.len() == CHECKS {
            checks.remove(0);
        }
        checks.push(check);
        Ok(())
    }

    /// After the general path read `c`'s `prototype`, spending `fuel` and
    /// making no reservation if `reservations` is unchanged, remembers its
    /// own slot with the check of `c` that holds.
    pub(super) fn remember_prototype(&mut self, c: V, fuel: u64, reservations: u64) {
        if reservations != self.reservations || self.remembered_check(c).is_none() {
            return;
        }
        let Some(entry) = self
            .instance_checks
            .0
            .iter()
            .position(|check| check.target == c)
        else {
            return;
        };
        let Some(own) = self.instance_checks.0[entry].chain[0] else {
            return;
        };
        let Some(id) = own
            .shape
            .as_number()
            .map(|n| ShapeId(n as u32))
            .filter(|&s| s != DICTIONARY)
        else {
            return;
        };
        let slot = self
            .state
            .shapes
            .find_slot(id, |candidate| {
                Ok(matches!(candidate, ShapeKey::Name(n) if **n == *b"prototype"))
            })
            .ok()
            .flatten();
        // An accessor is read by calling it, so its slot is never remembered.
        let slot = slot.filter(|&slot| {
            self.slot_value(own.storage, slot)
                .is_ok_and(|word| word.handle_id(K::Getter).is_none())
        });
        if let Some(slot) = slot {
            self.instance_checks.0[entry].prototype = Some((slot, fuel));
        }
    }
}

impl Realm {
    /// A remembered `prototype` read of `target` that still holds: the
    /// storage and slot to read and the fuel to spend.
    pub(super) fn remembered_prototype_read(&self, target: V) -> Option<(V, usize, u64)> {
        if self.seeded(counts::Seed::InstanceLookups) {
            return None;
        }
        let read = *self.prototype_reads.0.iter().find(|r| r.target == target)?;
        let holds = self.seeded(counts::Seed::PrototypeReadUnchecked)
            || (self.storage_of(target) == Some(read.own.storage)
                && self.storage_layout(read.own.storage) == Some(read.own));
        (read.epoch == self.feedback.epoch && holds).then_some((
            read.own.storage,
            read.slot,
            read.fuel,
        ))
    }

    /// After the general path read `target`'s `prototype`, spending `fuel`
    /// and making no reservation if `reservations` is unchanged, remembers
    /// its own slot.
    pub(super) fn remember_prototype_read(&mut self, target: V, fuel: u64, reservations: u64) {
        if reservations != self.reservations
            || self.seeded(counts::Seed::InstanceLookups)
            || !matches!(target.reference(), Some((K::Closure | K::Class, _)))
        {
            return;
        }
        let Some(own) = self.storage_of(target).and_then(|s| self.storage_layout(s)) else {
            return;
        };
        let Some(id) = own
            .shape
            .as_number()
            .map(|n| ShapeId(n as u32))
            .filter(|&s| s != DICTIONARY)
        else {
            return;
        };
        let slot = self
            .state
            .shapes
            .find_slot(id, |candidate| {
                Ok(matches!(candidate, ShapeKey::Name(n) if **n == *b"prototype"))
            })
            .ok()
            .flatten()
            .filter(|&slot| {
                self.slot_value(own.storage, slot)
                    .is_ok_and(|word| word.handle_id(K::Getter).is_none())
            });
        let Some(slot) = slot else {
            return;
        };
        let reads = &mut self.prototype_reads.0;
        reads.retain(|r| r.target != target);
        if reads.len() == CHECKS {
            reads.remove(0);
        }
        reads.push(PrototypeRead {
            target,
            epoch: self.feedback.epoch,
            own,
            slot,
            fuel,
        });
    }
}

impl Checks {
    /// Forgets every check: the epoch is about to wrap.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

impl Check {
    pub(super) fn handler(&self) -> (V, u64) {
        (self.handler, self.handler_fuel)
    }
    /// The own storage and slot of the constructor's `prototype`, with its fuel.
    pub(super) fn prototype(&self) -> Option<(V, usize, u64)> {
        let (slot, fuel) = self.prototype?;
        Some((self.chain[0]?.storage, slot, fuel))
    }
}
