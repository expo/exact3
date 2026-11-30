#![deny(unsafe_code)]
//! Inline property read/store fast paths for the confined raw interpreter.
//! No `unsafe` appears in this module; unchecked operations delegate to `ops`.

use super::{
    dispatch::{as_number, fetch_const, index_of, RegAccess},
    ops,
};
#[cfg(debug_assertions)]
use crate::counts;
use crate::{
    debit,
    dispatch::Word,
    heap::Heap,
    ic::{self, Feedback, Site, Slot, ABSENT},
    object,
    properties::AttributeTable,
    shape::{self, ShapeId},
    verify::Literal,
    HandleKind as K, JsValue as V, Run,
};
use exact_js_vm_api::bytecode::Op;

/// Backing bytes stay borrowed only inside one immutable instruction span.
#[inline(always)]
pub(super) fn dense_element<'a, const VALUE: bool>(
    heap: &'a Heap,
    array: V,
    key: V,
    cached: &mut Option<(V, &'a [[u8; 8]])>,
) -> Option<V> {
    let id = array.handle_id(K::Array)?;
    let index = index_of::<VALUE>(key)?;
    let words = match *cached {
        Some((receiver, words)) if receiver == array => words,
        _ => {
            let entry = heap.entry_for(id, K::Array)?;
            if entry.elements == crate::ElementKind::Dictionary {
                return None;
            }
            let words = heap.try_entry_bytes(entry)?.as_chunks::<8>().0;
            *cached = Some((array, words));
            words
        }
    };
    let v = V::word(u64::from_le_bytes(*words.get(index)?));
    (v != V::HOLE).then_some(v)
}

#[inline(always)]
pub(super) fn key_value(heap: &Heap, receiver: V, hit: crate::keyed::OwnKey) -> Option<V> {
    let own = if let Some(id) = receiver.handle_id(K::Instance) {
        ops::word_read_unchecked(ops::entry_bytes_unchecked(heap, id), 0)
    } else {
        receiver
    };
    let bytes = ops::entry_bytes_unchecked(heap, own.handle_id(K::Object)?);
    if ops::word_read_unchecked(bytes, 0) != hit.shape {
        return None;
    }
    // The matching live shape contains the inline word recorded at admission.
    let value = ops::word_read_unchecked(bytes, hit.index);
    (value != V::UNDEFINED && value.handle_id(K::Getter).is_none()).then_some(value)
}

struct InlineRecordRaw<'a> {
    receiver: V,
    prototype: Option<V>,
    bytes: &'a [u8],
    shape: V,
}

impl<'a> InlineRecordRaw<'a> {
    #[inline(always)]
    fn read<const OBJECT: bool>(heap: &'a Heap, receiver: V) -> Option<Self> {
        if OBJECT {
            let (own, prototype) = if let Some(id) = receiver.handle_id(K::Instance) {
                let bytes = ops::entry_bytes_unchecked(heap, id);
                (
                    ops::word_read_unchecked(bytes, 0),
                    Some(ops::word_read_unchecked(bytes, 1)),
                )
            } else {
                (receiver, None)
            };
            let id = own.handle_id(K::Object)?;
            let bytes = ops::entry_bytes_unchecked(heap, id);
            Some(Self {
                receiver,
                prototype,
                bytes,
                shape: ops::word_read_unchecked(bytes, 0),
            })
        } else {
            let (own, prototype) = if let Some(id) = receiver.handle_id(K::Instance) {
                let bytes = heap.try_entry_bytes(heap.entry_for(id, K::Instance)?)?;
                (ic::word_at(bytes, 0)?, Some(ic::word_at(bytes, 1)?))
            } else {
                (receiver, None)
            };
            let entry = heap.entry_for(own.handle_id(K::Object)?, K::Object)?;
            let bytes = heap.try_entry_bytes(entry)?;
            Some(Self {
                receiver,
                prototype,
                bytes,
                shape: ic::word_at(bytes, 0)?,
            })
        }
    }
}

pub(super) struct InlineReadsRaw<'a> {
    heap: &'a Heap,
    attributes: &'a AttributeTable,
    object_proto: V,
    sites: Option<&'a [Site]>,
    stats: &'a mut ic::IcStats,
    generation: u64,
    epoch: u32,
    record: Option<InlineRecordRaw<'a>>,
    #[cfg(debug_assertions)]
    seeds: (bool, bool, bool, bool, bool, bool, bool),
}

#[inline(always)]
pub(super) fn inline_constant<const FETCH: bool>(
    word: Word,
    constants: &[Literal],
    strings: &[(V, u64)],
    generation: u64,
) -> Option<(usize, V, u64)> {
    let (dest, index) = word.immediate_operands(Op::LoadConst)?;
    let Literal::String(bytes) = fetch_const::<FETCH>(constants, index as usize) else {
        return None;
    };
    let &(value, made) = if FETCH {
        ops::table_get(strings, index as usize)
    } else {
        strings.get(index as usize)?
    };
    (made == generation).then_some((dest as usize, value, bytes.len() as u64))
}

impl<'a> InlineReadsRaw<'a> {
    #[inline(always)]
    pub(super) fn new(
        heap: &'a Heap,
        attributes: &'a AttributeTable,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        #[cfg(debug_assertions)] seeds: (bool, bool, bool, bool, bool, bool, bool),
    ) -> Self {
        Self {
            #[cfg(debug_assertions)]
            seeds,
            heap,
            attributes,
            object_proto,
            sites: feedback.functions.get(&row).map(Vec::as_slice),
            stats: &mut feedback.stats,
            generation: feedback.shapes_generation,
            epoch: feedback.epoch,
            record: None,
        }
    }

    #[inline]
    pub(super) fn execute<
        const FETCH: bool,
        const VALUE: bool,
        const OBJECT: bool,
        R: RegAccess,
    >(
        &mut self,
        word: Word,
        regs: &R,
        constants: &[Literal],
    ) -> Option<(usize, V, u64)> {
        if let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) {
            let receiver = regs.get(b as usize);
            if let Some(id) = receiver.handle_id(K::Array) {
                if let Literal::String(name) = fetch_const::<FETCH>(constants, key as usize) {
                    if name == b"length" && !self.attributes.contains_key(&id) {
                        let entry = self.heap.entry_for(id, K::Array)?;
                        if entry.elements != crate::ElementKind::Dictionary {
                            let len = self.heap.try_entry_bytes(entry)?.len() / 8;
                            return Some((a as usize, V::number(len as f64), 0));
                        }
                    }
                }
            }
            let (value, fuel) = self.property::<FETCH, OBJECT>(receiver, key, site)?;
            return Some((a as usize, value, fuel));
        }
        let [a, b, c, _] = word.packed_operands(Op::GetElem)?;
        let index = index_of::<VALUE>(regs.get(c as usize))?;
        let value = self
            .heap
            .packed_array_element(regs.get(b as usize), index)?;
        Some((a as usize, value, 0))
    }

    fn property<const FETCH: bool, const OBJECT: bool>(
        &mut self,
        receiver: V,
        key: u32,
        site: u32,
    ) -> Option<(V, u64)> {
        #[cfg(debug_assertions)]
        if self.seeds.5 {
            return None;
        }
        #[cfg(debug_assertions)]
        let feedback_rows_seeded = self.seeds.6;
        #[cfg(not(debug_assertions))]
        let feedback_rows_seeded = false;
        let sites = self.sites?;
        let site = if FETCH && !feedback_rows_seeded {
            ops::table_get(sites, site as usize)
        } else {
            sites.get(site as usize)?
        };
        if site.mega || site.entries.is_empty() {
            return None;
        }
        let heap = self.heap;
        if self
            .record
            .as_ref()
            .is_none_or(|record| record.receiver != receiver)
        {
            self.record = InlineRecordRaw::read::<OBJECT>(heap, receiver);
        }
        let record = self.record.as_ref()?;
        let matches = |slot: &Slot| slot.key == key && record.shape == slot.shape_word;
        let (position, slot) = match site.entries.as_slice() {
            [slot] => (0, matches(slot).then_some(slot)?),
            entries => entries.iter().enumerate().find(|(_, slot)| matches(slot))?,
        };
        if slot.shapes_generation != self.generation {
            return None;
        }
        #[cfg(debug_assertions)]
        if self.seeds.0 && (slot.offset / 2 > shape::INLINE) {
            return None;
        }
        #[cfg(debug_assertions)]
        let unguarded = self.seeds.1 && slot.offset == ABSENT;
        #[cfg(not(debug_assertions))]
        let unguarded = false;
        let bytes = if let Some((prototype, owner, epoch)) = slot.prototype {
            if (epoch >> 32) as u32 != self.epoch && !unguarded {
                return None;
            }
            let actual = match record.prototype {
                Some(proto) => proto,
                None => object::proto_for(self.attributes, self.object_proto, receiver),
            };
            let mut owner = owner;
            if actual != prototype {
                let (storage, recorded) = if unguarded {
                    self.sibling::<false>(prototype, actual)?
                } else {
                    self.sibling::<OBJECT>(prototype, actual)?
                };
                if owner == recorded {
                    owner = storage;
                }
            }
            if slot.offset == ABSENT {
                self.hit(site, position);
                return Some((V::UNDEFINED, slot.fuel));
            }
            if OBJECT {
                let id = owner.handle_id(K::Object)?;
                ops::entry_bytes_unchecked(heap, id)
            } else {
                heap.entry_bytes(heap.entry_for(owner.handle_id(K::Object)?, K::Object)?)
                    .ok()?
            }
        } else {
            record.bytes
        };
        let index = slot.offset / 2;
        #[cfg(debug_assertions)]
        let dict_seed = self.seeds.4;
        #[cfg(not(debug_assertions))]
        let dict_seed = false;
        let value = if OBJECT && !dict_seed {
            let dictionary = ops::word_read_unchecked(bytes, 0) == ic::dictionary_word();
            if dictionary {
                ops::word_read_unchecked(bytes, slot.offset)
            } else if index <= shape::INLINE {
                ops::word_read_unchecked(bytes, index)
            } else {
                let overflow = ops::word_read_unchecked(bytes, shape::INLINE + 1);
                let overflow_id = overflow.handle_id(K::Slots)?;
                let overflow_bytes = ops::entry_bytes_unchecked(heap, overflow_id);
                ops::word_read_unchecked(overflow_bytes, index - shape::INLINE - 1)
            }
        } else {
            let dictionary = !dict_seed && ic::word_at(bytes, 0)? == ic::dictionary_word();
            if dictionary {
                ic::word_at(bytes, slot.offset)?
            } else if index <= shape::INLINE {
                ic::word_at(bytes, index)?
            } else {
                let overflow = ic::word_at(bytes, shape::INLINE + 1)?;
                let entry = heap.entry_for(overflow.handle_id(K::Slots)?, K::Slots)?;
                ic::word_at(heap.try_entry_bytes(entry)?, index - shape::INLINE - 1)?
            }
        };
        if value == V::UNDEFINED || value.handle_id(K::Getter).is_some() {
            return None;
        }
        self.hit(site, position);
        Some((value, slot.fuel))
    }

    fn sibling<const OBJECT: bool>(&self, recorded: V, actual: V) -> Option<(V, V)> {
        #[cfg(debug_assertions)]
        if self.seeds.2 {
            return None;
        }
        let heap = self.heap;
        let parts = |v: V| -> Option<(V, V, V)> {
            if OBJECT {
                let (storage, proto) = if let Some(id) = v.handle_id(K::Instance) {
                    let bytes = ops::entry_bytes_unchecked(heap, id);
                    (
                        ops::word_read_unchecked(bytes, 0),
                        ops::word_read_unchecked(bytes, 1),
                    )
                } else {
                    v.handle_id(K::Object)?;
                    (v, object::proto_for(self.attributes, self.object_proto, v))
                };
                let storage_id = storage.handle_id(K::Object)?;
                let bytes = ops::entry_bytes_unchecked(heap, storage_id);
                Some((storage, ops::word_read_unchecked(bytes, 0), proto))
            } else {
                let (storage, proto) = if let Some(id) = v.handle_id(K::Instance) {
                    let bytes = heap.try_entry_bytes(heap.entry_for(id, K::Instance)?)?;
                    (ic::word_at(bytes, 0)?, ic::word_at(bytes, 1)?)
                } else {
                    v.handle_id(K::Object)?;
                    (v, object::proto_for(self.attributes, self.object_proto, v))
                };
                let entry = heap.entry_for(storage.handle_id(K::Object)?, K::Object)?;
                Some((
                    storage,
                    ic::word_at(heap.try_entry_bytes(entry)?, 0)?,
                    proto,
                ))
            }
        };
        let (storage, shape, proto) = parts(actual)?;
        let (recorded, recorded_shape, recorded_proto) = parts(recorded)?;
        #[cfg(debug_assertions)]
        let parent = self.seeds.3 || proto == recorded_proto;
        #[cfg(not(debug_assertions))]
        let parent = proto == recorded_proto;
        (shape == recorded_shape && shape != ic::dictionary_word() && parent)
            .then_some((storage, recorded))
    }

    #[inline(always)]
    fn hit(&mut self, site: &Site, position: usize) {
        self.stats.shape_comparisons += position as u64 + 1;
        #[cfg(test)]
        {
            self.stats.inline_reads += 1;
        }
        if site.entries.len() == 1 {
            self.stats.monomorphic_hits += 1;
        } else {
            self.stats.polymorphic_hits += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn store_hit_values<const FETCH: bool, const VALUE: bool, const OBJECT: bool>(
    state: &mut crate::State,
    feedback: &mut Feedback,
    remaining: &mut u64,
    #[cfg(test)] debit_scale: u64,
    #[cfg(debug_assertions)] store_seeds: (bool, bool, bool),
    obj: V,
    value: V,
    key: u32,
    site_idx: u32,
    row: u32,
) -> Run<bool> {
    #[cfg(debug_assertions)]
    let (general_stores, store_unchecked, feedback_rows_seeded) = store_seeds;
    #[cfg(not(debug_assertions))]
    let (general_stores, store_unchecked, feedback_rows_seeded) = (false, false, false);
    if general_stores {
        return Ok(false);
    }
    let heap = &state.heap;
    let own = if let Some(id) = obj.handle_id(K::Instance) {
        if OBJECT {
            let bytes = ops::entry_bytes_unchecked(heap, id);
            ops::word_read_unchecked(bytes, 0)
        } else {
            let Some(entry) = heap.entry_for(id, K::Instance) else {
                return Ok(false);
            };
            match ic::word_at(heap.entry_bytes(entry)?, 0) {
                Some(own) => own,
                None => return Ok(false),
            }
        }
    } else {
        obj
    };
    let Some(id) = own.handle_id(K::Object) else {
        return Ok(false);
    };
    if own == state.object_proto
        || (state.attributes.contains_key(&id) && !store_unchecked)
        || (!state.views.is_empty() && state.views.contains_key(&id))
    {
        return Ok(false);
    }
    let record = if OBJECT {
        ops::entry_bytes_unchecked(heap, id)
    } else {
        let Some(entry) = heap.entry_for(id, K::Object) else {
            return Ok(false);
        };
        heap.entry_bytes(entry)?
    };
    let shape = if OBJECT {
        ops::word_read_unchecked(record, 0)
    } else {
        let Some(shape) = ic::word_at(record, 0) else {
            return Ok(false);
        };
        shape
    };
    let Some(sites) = feedback.functions.get(&row) else {
        return Ok(false);
    };
    let site = if FETCH && !feedback_rows_seeded {
        ops::table_get(sites, site_idx as usize)
    } else {
        let Some(site) = sites.get(site_idx as usize) else {
            return Ok(false);
        };
        site
    };
    let matches = |s: &Slot| s.key == key && s.shape_word == shape;
    let (position, slot) = if site.mega {
        let Some(shape_id) = as_number::<VALUE>(shape).map(|n| ShapeId(n as u32)) else {
            return Ok(false);
        };
        match feedback.mega.get(&(shape_id, key)).filter(|s| matches(s)) {
            Some(slot) => (None, *slot),
            None => return Ok(false),
        }
    } else {
        match site.entries.iter().position(matches) {
            Some(at) => (Some((at, site.entries.len())), site.entries[at]),
            None => return Ok(false),
        }
    };
    if slot.prototype.is_some()
        || slot.offset == ABSENT
        || slot.shapes_generation != feedback.shapes_generation
    {
        return Ok(false);
    }
    let index = slot.offset / 2;
    let (holder, holder_id, at, current) = if OBJECT {
        if index <= shape::INLINE {
            (own, id, index, ops::word_read_unchecked(record, index))
        } else {
            let overflow = ops::word_read_unchecked(record, shape::INLINE + 1);
            let Some(overflow_id) = overflow.handle_id(K::Slots) else {
                return Ok(false);
            };
            let overflow_bytes = ops::entry_bytes_unchecked(heap, overflow_id);
            let at = index - shape::INLINE - 1;
            (
                overflow,
                overflow_id,
                at,
                ops::word_read_unchecked(overflow_bytes, at),
            )
        }
    } else if index <= shape::INLINE {
        let Some(current) = ic::word_at(record, index) else {
            return Ok(false);
        };
        (own, id, index, current)
    } else {
        let Some(overflow) = ic::word_at(record, shape::INLINE + 1) else {
            return Ok(false);
        };
        let Some(overflow_id) = overflow.handle_id(K::Slots) else {
            return Ok(false);
        };
        let Some(entry) = heap.entry_for(overflow_id, K::Slots) else {
            return Ok(false);
        };
        let at = index - shape::INLINE - 1;
        let Some(current) = ic::word_at(heap.entry_bytes(entry)?, at) else {
            return Ok(false);
        };
        (overflow, overflow_id, at, current)
    };
    if current.handle_id(K::Getter).is_some() {
        return Ok(false);
    }
    match position {
        None => feedback.stats.megamorphic_hits += 1,
        Some((at, 1)) => {
            feedback.stats.shape_comparisons += at as u64 + 1;
            feedback.stats.monomorphic_hits += 1;
        }
        Some((at, _)) => {
            feedback.stats.shape_comparisons += at as u64 + 1;
            feedback.stats.polymorphic_hits += 1;
        }
    }
    #[cfg(debug_assertions)]
    counts::bump(&state.counts.store_hits, 1);
    #[cfg(debug_assertions)]
    counts::bump(&state.counts.fuel_checks, 1);
    #[cfg(test)]
    let amount = slot.fuel * debit_scale;
    #[cfg(not(test))]
    let amount = slot.fuel;
    debit(remaining, &mut state.fuel, amount)?;
    if OBJECT {
        ops::object_word_write_unchecked(&mut state.heap, holder_id, at, value);
    } else {
        state.heap.set_word(holder, at, value)?;
    }
    Ok(true)
}
