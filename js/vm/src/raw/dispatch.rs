#![deny(unsafe_code)]
//! Const-specialized interpreter loop backed by the confined unchecked
//! primitives in `ops`. No `unsafe` appears in this module.

use super::ops::{self, RawValue};
use crate::{
    counts, debit,
    dispatch::{self, Word},
    heap::Heap,
    ic::{self, Feedback, Site, Slot, ABSENT},
    object,
    properties::AttributeTable,
    shape::{self, ShapeId},
    suspension::Segment,
    verify::{Body, Instruction, Literal},
    vm::{self, Control},
    HandleKind as K, JsValue as V, Realm, Run,
};
use exact_js_vm_api::{bytecode::Op, Failure, Host, LimitKind};

trait RegAccess {
    fn get(&self, idx: usize) -> V;
    fn set(&mut self, idx: usize, val: V);
}

struct SafeRegs<'a>(&'a mut [V]);
impl RegAccess for SafeRegs<'_> {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        self.0[idx]
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        self.0[idx] = val;
    }
}

struct RawSliceRegs<'a>(&'a mut [V]);
impl RegAccess for RawSliceRegs<'_> {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        ops::reg_get(self.0, idx)
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        ops::reg_set(self.0, idx, val);
    }
}

struct RawPtrRegs(*mut V);
impl RegAccess for RawPtrRegs {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        ops::reg_ptr_get(self.0, idx)
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        ops::reg_ptr_set(self.0, idx, val);
    }
}

#[inline(always)]
fn ptr_diff(end: *const Word, start: *const Word) -> usize {
    (end as usize - start as usize) / core::mem::size_of::<Word>()
}

#[inline(always)]
fn fetch_const<const FETCH: bool>(constants: &[Literal], idx: usize) -> &Literal {
    if FETCH {
        ops::table_get(constants, idx)
    } else {
        &constants[idx]
    }
}

#[inline(always)]
fn fetch_global<const FETCH: bool>(globals: &[V], idx: usize) -> V {
    if FETCH {
        *ops::table_get(globals, idx)
    } else {
        globals[idx]
    }
}

#[inline(always)]
fn store_global<const FETCH: bool>(globals: &mut [V], idx: usize, val: V) {
    if FETCH {
        ops::global_set(globals, idx, val);
    } else {
        globals[idx] = val;
    }
}

#[inline(always)]
fn as_number<const VALUE: bool>(v: V) -> Option<f64> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Number(n) => Some(n),
            _ => None,
        }
    } else {
        v.as_number()
    }
}

#[inline(always)]
fn as_bool<const VALUE: bool>(v: V) -> Option<bool> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Bool(b) => Some(b),
            _ => None,
        }
    } else {
        v.as_bool()
    }
}

#[inline(always)]
fn is_object<const VALUE: bool>(v: V) -> bool {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Native(id) => id < 0x2_0000,
            RawValue::Handle(k, _) => !matches!(k, K::String | K::Symbol | K::BigInt),
            _ => false,
        }
    } else {
        v.is_object()
    }
}

#[inline(always)]
fn truthy<const VALUE: bool>(v: V) -> Option<bool> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Bool(b) => Some(b),
            RawValue::Number(n) => Some(n != 0.0 && !n.is_nan()),
            RawValue::Null | RawValue::Undefined => Some(false),
            RawValue::Handle(K::String | K::BigInt, _) => None,
            RawValue::Handle(_, _) | RawValue::Native(_) | RawValue::Hole => Some(true),
        }
    } else {
        dispatch::truthy(v)
    }
}

#[inline(always)]
fn strictly_equal<const VALUE: bool>(x: V, y: V) -> Option<bool> {
    if VALUE {
        if let (RawValue::Number(a), RawValue::Number(b)) =
            (ops::decode_value(x), ops::decode_value(y))
        {
            return Some(a == b);
        }
        if x == y {
            return Some(true);
        }
        match (ops::decode_value(x), ops::decode_value(y)) {
            (RawValue::Handle(K::String, _), RawValue::Handle(K::String, _))
            | (RawValue::Handle(K::BigInt, _), RawValue::Handle(K::BigInt, _)) => None,
            _ => Some(false),
        }
    } else {
        dispatch::strictly_equal(x, y)
    }
}

#[inline(always)]
fn loosely_equal<const VALUE: bool>(x: V, y: V) -> Option<bool> {
    if VALUE {
        if strictly_equal::<true>(x, y)? {
            return Some(true);
        }
        let nullish = |v| matches!(v, V::NULL | V::UNDEFINED);
        if nullish(x) || nullish(y) {
            return Some(nullish(x) && nullish(y));
        }
        (as_number::<true>(x).is_some() && as_number::<true>(y).is_some()).then_some(false)
    } else {
        dispatch::loosely_equal(x, y)
    }
}

#[inline(always)]
fn index_of<const VALUE: bool>(v: V) -> Option<usize> {
    let n = as_number::<VALUE>(v)?;
    let index = n as u32;
    (n == f64::from(index)).then_some(index as usize)
}

#[inline(always)]
fn read_record_word<const OBJECT: bool>(heap: &Heap, v: V, kind: K, idx: usize) -> Option<V> {
    if OBJECT {
        let id = v.handle_id(kind)?;
        let bytes = ops::entry_bytes_unchecked(heap, id);
        Some(ops::word_read_unchecked(bytes, idx))
    } else {
        dispatch::record_word(heap, v, kind, idx)
    }
}

#[inline(always)]
fn unpack_word<const FETCH: bool>(body: &Body, word: Word) -> Instruction {
    if FETCH {
        let scalar = match word.reduction_index() {
            Some(index) => ops::table_get(&body.reductions, index).original,
            None => word,
        };
        if scalar.opcode() == dispatch::WIDE {
            return *ops::table_get(&body.wide, (scalar.0 >> 8) as usize);
        }
        scalar.unpack(&body.wide)
    } else {
        body.unpack(word)
    }
}

enum Step {
    Next,
    Jump(u32),
    Cold,
}

#[inline(always)]
fn step<const FETCH: bool, const VALUE: bool, const OBJECT: bool, R: RegAccess>(
    word: Word,
    regs: &mut R,
    globals: &mut [V],
    heap: &Heap,
    closure: V,
    constants: &[Literal],
) -> Step {
    use dispatch::*;
    let a = word.a();
    let b = word.b();
    let opcode = word.opcode();
    macro_rules! numeric {
        ($op:ident) => {{
            let (Some(x), Some(y)) = (
                as_number::<VALUE>(regs.get(b)),
                as_number::<VALUE>(regs.get(word.c())),
            ) else {
                return Step::Cold;
            };
            number_binary(Op::$op, x, y)
        }};
    }
    let v = match opcode {
        LOAD_INT => V::int(word.imm() as i32),
        LOAD_UNDEF => V::UNDEFINED,
        LOAD_NULL => V::NULL,
        LOAD_BOOL => V::bool(b != 0),
        LOAD_GLOBAL => fetch_global::<FETCH>(globals, word.imm() as usize),
        LOAD_CONST => {
            let Literal::Word(lit) = *fetch_const::<FETCH>(constants, word.imm() as usize) else {
                return Step::Cold;
            };
            lit
        }
        STORE_GLOBAL => {
            let global = word.imm() as usize;
            if (2..=4).contains(&global) {
                return Step::Cold;
            }
            store_global::<FETCH>(globals, global, regs.get(a));
            return Step::Next;
        }
        LOAD_UPVALUE => {
            let Some(v) = read_record_word::<OBJECT>(heap, closure, K::Closure, 1 + b) else {
                return Step::Cold;
            };
            v
        }
        LOAD_CELL => {
            let Some(v) = read_record_word::<OBJECT>(heap, regs.get(b), K::Cell, 0) else {
                return Step::Cold;
            };
            v
        }
        MOVE => regs.get(b),
        CHECK_BINDING => {
            return if regs.get(a) != fetch_global::<FETCH>(globals, b) {
                Step::Next
            } else {
                Step::Cold
            };
        }
        CHECK_FUEL => return Step::Next,
        JUMP => return Step::Jump(word.imm()),
        JUMP_IF_FALSE | JUMP_IF_TRUE => {
            let Some(test) = as_bool::<VALUE>(regs.get(a)) else {
                return Step::Cold;
            };
            return if test == (opcode == JUMP_IF_TRUE) {
                Step::Jump(word.imm())
            } else {
                Step::Next
            };
        }
        TO_NUMBER | TO_NUMERIC => {
            let Some(n) = as_number::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::number(n)
        }
        NOT => {
            let Some(test) = self::truthy::<VALUE>(regs.get(b)) else {
                return Step::Cold;
            };
            V::bool(!test)
        }
        STRICT_EQ => {
            let Some(eq) = self::strictly_equal::<VALUE>(regs.get(b), regs.get(word.c())) else {
                return Step::Cold;
            };
            V::bool(eq)
        }
        IS_OBJECT => V::bool(is_object::<VALUE>(regs.get(b))),
        ADD | INCREMENT => numeric!(Add),
        SUB | DECREMENT => numeric!(Sub),
        MUL => numeric!(Mul),
        DIV => numeric!(Div),
        MOD => numeric!(Mod),
        LT => numeric!(Lt),
        LE => numeric!(Le),
        GT => numeric!(Gt),
        GE => numeric!(Ge),
        _ => return Step::Cold,
    };
    regs.set(a, v);
    Step::Next
}

#[inline(never)]
fn step_rare<const FETCH: bool, const VALUE: bool, R: RegAccess>(
    word: Word,
    regs: &mut R,
    helpers: Option<&[Option<V>]>,
    bitwise_enabled: bool,
) -> Step {
    use dispatch::*;
    let (a, b) = (word.a(), word.b());
    let opcode = word.opcode();
    let v = match opcode {
        JUMP_IF_FALSE | JUMP_IF_TRUE => {
            let Some(test) = self::truthy::<VALUE>(regs.get(a)) else {
                return Step::Cold;
            };
            return if test == (opcode == JUMP_IF_TRUE) {
                Step::Jump(word.imm())
            } else {
                Step::Next
            };
        }
        EQ => {
            let Some(eq) = self::loosely_equal::<VALUE>(regs.get(b), regs.get(word.c())) else {
                return Step::Cold;
            };
            V::bool(eq)
        }
        BIT_AND | BIT_OR | BIT_XOR | SHL | SHR | USHR => {
            let (true, Some(x), Some(y)) = (
                bitwise_enabled,
                as_number::<VALUE>(regs.get(b)),
                as_number::<VALUE>(regs.get(word.c())),
            ) else {
                return Step::Cold;
            };
            dispatch::bitwise(opcode, x, y)
        }
        CORE_GLOBAL => {
            let Some(helpers) = helpers else {
                return Step::Cold;
            };
            let entry = if FETCH {
                *ops::table_get(helpers, b)
            } else {
                match helpers.get(b) {
                    Some(v) => *v,
                    None => return Step::Cold,
                }
            };
            let Some(helper) = entry else {
                return Step::Cold;
            };
            helper
        }
        _ => return Step::Cold,
    };
    regs.set(a, v);
    Step::Next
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
                let bytes = heap.entry_bytes(heap.entry_for(id, K::Instance)?).ok()?;
                (ic::word_at(bytes, 0)?, Some(ic::word_at(bytes, 1)?))
            } else {
                (receiver, None)
            };
            let entry = heap.entry_for(own.handle_id(K::Object)?, K::Object)?;
            let bytes = heap.entry_bytes(entry).ok()?;
            Some(Self {
                receiver,
                prototype,
                bytes,
                shape: ic::word_at(bytes, 0)?,
            })
        }
    }
}

struct InlineReadsRaw<'a> {
    heap: &'a Heap,
    attributes: &'a AttributeTable,
    object_proto: V,
    sites: Option<&'a [Site]>,
    stats: &'a mut ic::IcStats,
    generation: u64,
    epoch: u32,
    record: Option<InlineRecordRaw<'a>>,
    turn_strings: Option<(&'a [(V, u64)], u64)>,
    #[cfg(debug_assertions)]
    seeds: (bool, bool, bool, bool, bool, bool, bool),
}

impl<'a> InlineReadsRaw<'a> {
    #[inline(always)]
    fn new(
        heap: &'a Heap,
        attributes: &'a AttributeTable,
        object_proto: V,
        feedback: &'a mut Feedback,
        row: u32,
        turn_strings: Option<(&'a [(V, u64)], u64)>,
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
            turn_strings,
        }
    }

    #[inline(always)]
    fn constant<const FETCH: bool>(
        &self,
        word: Word,
        constants: &[Literal],
    ) -> Option<(usize, V, u64)> {
        let (dest, index) = word.immediate_operands(Op::LoadConst)?;
        let Literal::String(bytes) = fetch_const::<FETCH>(constants, index as usize) else {
            return None;
        };
        let (strings, generation) = self.turn_strings?;
        let &(value, made) = if FETCH {
            ops::table_get(strings, index as usize)
        } else {
            strings.get(index as usize)?
        };
        (made == generation).then_some((dest as usize, value, bytes.len() as u64))
    }

    #[inline]
    fn execute<const FETCH: bool, const VALUE: bool, const OBJECT: bool, R: RegAccess>(
        &mut self,
        word: Word,
        regs: &R,
    ) -> Option<(usize, V, u64)> {
        if let Some([a, b, key, site]) = word.packed_operands(Op::GetProp) {
            let (value, fuel) = self.property::<FETCH, OBJECT>(regs.get(b as usize), key, site)?;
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
                ic::word_at(heap.entry_bytes(entry).ok()?, index - shape::INLINE - 1)?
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
                    let bytes = heap.entry_bytes(heap.entry_for(id, K::Instance)?).ok()?;
                    (ic::word_at(bytes, 0)?, ic::word_at(bytes, 1)?)
                } else {
                    v.handle_id(K::Object)?;
                    (v, object::proto_for(self.attributes, self.object_proto, v))
                };
                let entry = heap.entry_for(storage.handle_id(K::Object)?, K::Object)?;
                Some((
                    storage,
                    ic::word_at(heap.entry_bytes(entry).ok()?, 0)?,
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
fn store_hit_values<const FETCH: bool, const VALUE: bool, const OBJECT: bool>(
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

#[inline(always)]
fn spend_raw(realm: &mut Realm, amount: u64) -> Run<()> {
    #[cfg(debug_assertions)]
    counts::bump(&realm.state.counts.fuel_checks, 1);
    #[cfg(test)]
    let amount = amount * realm.debit_scale;
    debit(&mut realm.remaining, &mut realm.state.fuel, amount)
}

pub(super) fn run<
    const REGS: bool,
    const FETCH: bool,
    const PTRS: bool,
    const VALUE: bool,
    const OBJECT: bool,
>(
    realm: &mut Realm,
    boundary: usize,
    host: &mut dyn Host,
) -> Run<V> {
    let p = realm.program()?;
    loop {
        let f = realm.frames.last().unwrap();
        let (func, base, closure) = (f.func, f.base(), f.closure);
        let body = if FETCH {
            ops::table_get(&p.functions, func as usize)
        } else {
            &p.functions[func as usize]
        };
        #[cfg(debug_assertions)]
        let seeded = realm.general_dispatch();
        #[cfg(debug_assertions)]
        let record_words = realm.seeded(counts::Seed::RecordWord);
        let bitwise_enabled = p.fuel_version >= 7;
        let helpers: Option<&[Option<V>]> = if realm.seeded(counts::Seed::HelperSearch) {
            None
        } else {
            Some(&p.helpers)
        };
        let (inst, pc) = if PTRS {
            let code_base = body.code.as_ptr();
            let mut ip = ops::code_ptr_seek(code_base, f.pc as usize);
            let mut fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
            loop {
                if realm.remaining == 0 {
                    let pc = ptr_diff(ip, code_base) as u32;
                    let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                        pc.saturating_sub(1)
                    } else {
                        pc
                    };
                    realm.frames.last_mut().unwrap().pc = saved_pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let first = ops::code_ptr_read(ip);
                if let Some(index) = first.reduction_index() {
                    let reduction = if FETCH {
                        ops::table_get(&body.reductions, index)
                    } else {
                        &body.reductions[index]
                    };
                    if realm.reduce_bytes(reduction, base).is_some() {
                        #[cfg(debug_assertions)]
                        counts::bump(&realm.state.counts.reductions, 1);
                        fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                        continue;
                    }
                }
                let span = first.span().min(realm.remaining) as usize;
                let mut cold = None;
                let mut extra = 0u64;
                let mut cur = ip;
                let mut span_limit = ops::code_ptr_seek(ip, span);
                let mut next_ip = span_limit;
                let mut used = span;
                #[cfg(debug_assertions)]
                let span_seeds = (
                    realm.seeded(counts::Seed::SpanReads),
                    realm.seeded(counts::Seed::SpanAbsenceUnguarded),
                    realm.seeded(counts::Seed::PrototypeIdentity),
                    realm.seeded(counts::Seed::SiblingParent),
                    realm.seeded(counts::Seed::DictionarySlotShaped),
                    realm.seeded(counts::Seed::SiteMiss),
                    realm.seeded(counts::Seed::FeedbackRows),
                );
                let turn_strings = (vm::state_strings_current(realm)
                    && realm.constant_strings.len() == p.constants.len())
                .then_some((&realm.constant_strings[..], realm.string_generation));
                let state = &mut realm.state;
                let mut inline = InlineReadsRaw::new(
                    &state.heap,
                    &state.attributes,
                    state.object_proto,
                    &mut realm.feedback,
                    body.site_row,
                    turn_strings,
                    #[cfg(debug_assertions)]
                    span_seeds,
                );
                let globals = &mut state.globals;
                let remaining = realm.remaining;
                while cur < span_limit {
                    let word = ops::code_ptr_read(cur);
                    cur = ops::code_ptr_seek(cur, 1);
                    #[cfg(debug_assertions)]
                    counts::bump(&state.counts.ops[word.opcode() as usize], 1);
                    #[cfg(debug_assertions)]
                    if (seeded && word.seeded_general()) || (record_words && word.reads_record()) {
                        cold = Some(word);
                        used = ptr_diff(cur, ip);
                        next_ip = cur;
                        break;
                    }
                    match step::<FETCH, VALUE, OBJECT, _>(
                        word,
                        &mut fp,
                        globals,
                        &state.heap,
                        closure,
                        &p.constants,
                    ) {
                        Step::Next => continue,
                        Step::Jump(target) => {
                            debug_assert_eq!(cur, span_limit);
                            next_ip = ops::code_ptr_seek(code_base, target as usize);
                            break;
                        }
                        Step::Cold => {}
                    }
                    if word.rare() {
                        match step_rare::<FETCH, VALUE, _>(word, &mut fp, helpers, bitwise_enabled)
                        {
                            Step::Next => continue,
                            Step::Jump(target) => {
                                debug_assert_eq!(cur, span_limit);
                                next_ip = ops::code_ptr_seek(code_base, target as usize);
                                break;
                            }
                            Step::Cold => {}
                        }
                    }
                    let read = if word.loads_constant() {
                        inline.constant::<FETCH>(word, &p.constants)
                    } else {
                        let read = inline.execute::<FETCH, VALUE, OBJECT, _>(word, &fp);
                        #[cfg(debug_assertions)]
                        if read.is_some() {
                            counts::bump(&state.counts.inline_reads, 1);
                        }
                        read
                    };
                    if let Some((dest, value, fuel)) = read {
                        let done = ptr_diff(cur, ip) as u64;
                        if fuel > remaining - done - extra {
                            let pc = ptr_diff(cur, code_base) as u32;
                            realm.frames.last_mut().unwrap().pc = pc;
                            spend_raw(realm, remaining)?;
                            return Err(Failure::Limit(LimitKind::Fuel));
                        }
                        extra += fuel;
                        let new_end = (span as u64).min(remaining - extra) as usize;
                        span_limit = ops::code_ptr_seek(ip, new_end);
                        next_ip = span_limit;
                        used = new_end;
                        fp.set(dest, value);
                        continue;
                    }
                    cold = Some(word);
                    used = ptr_diff(cur, ip);
                    next_ip = cur;
                    break;
                }
                ip = next_ip;
                #[cfg(test)]
                {
                    realm.block_debits += 1;
                }
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.fuel_checks, 1);
                #[cfg(test)]
                let amount = (used as u64 + extra) * realm.debit_scale;
                #[cfg(not(test))]
                let amount = used as u64 + extra;
                debit(&mut realm.remaining, &mut realm.state.fuel, amount)?;
                let Some(word) = cold else { continue };
                if let Some([a, key, c, site_idx]) = word.packed_operands(Op::SetProp) {
                    let obj = fp.get(a as usize);
                    let val = fp.get(c as usize);
                    #[cfg(debug_assertions)]
                    let store_seeds = (
                        realm.seeded(counts::Seed::GeneralStores),
                        realm.seeded(counts::Seed::StoreUnchecked),
                        realm.seeded(counts::Seed::FeedbackRows),
                    );
                    match store_hit_values::<FETCH, VALUE, OBJECT>(
                        &mut realm.state,
                        &mut realm.feedback,
                        &mut realm.remaining,
                        #[cfg(test)]
                        realm.debit_scale,
                        #[cfg(debug_assertions)]
                        store_seeds,
                        obj,
                        val,
                        key,
                        site_idx,
                        body.site_row,
                    ) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(e) => {
                            let pc = ptr_diff(ip, code_base) as u32;
                            realm.frames.last_mut().unwrap().pc = pc;
                            return Err(e);
                        }
                    }
                }
                let pc = ptr_diff(ip, code_base) as u32;
                let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                    pc.saturating_sub(1)
                } else {
                    pc
                };
                realm.frames.last_mut().unwrap().pc = saved_pc;
                let inst = unpack_word::<FETCH>(body, word);
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.general[inst.op as usize], 1);
                break (inst, pc);
            }
        } else {
            let mut pc = f.pc;
            let inst = loop {
                if realm.remaining == 0 {
                    realm.frames.last_mut().unwrap().pc = pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let start = pc as usize;
                let (first, slice) = if FETCH {
                    ops::fetch_span(&body.code, start, realm.remaining)
                } else {
                    let first = body.code[start];
                    let span = first.span().min(realm.remaining) as usize;
                    (first, &body.code[start..start + span])
                };
                if let Some(index) = first.reduction_index() {
                    let reduction = if FETCH {
                        ops::table_get(&body.reductions, index)
                    } else {
                        &body.reductions[index]
                    };
                    if realm.reduce_bytes(reduction, base).is_some() {
                        #[cfg(debug_assertions)]
                        counts::bump(&realm.state.counts.reductions, 1);
                        continue;
                    }
                }
                let span = slice.len();
                let mut cold = None;
                let mut used = span;
                let mut extra = 0u64;
                let mut end = span;
                #[cfg(debug_assertions)]
                let span_seeds = (
                    realm.seeded(counts::Seed::SpanReads),
                    realm.seeded(counts::Seed::SpanAbsenceUnguarded),
                    realm.seeded(counts::Seed::PrototypeIdentity),
                    realm.seeded(counts::Seed::SiblingParent),
                    realm.seeded(counts::Seed::DictionarySlotShaped),
                    realm.seeded(counts::Seed::SiteMiss),
                    realm.seeded(counts::Seed::FeedbackRows),
                );
                let turn_strings = (vm::state_strings_current(realm)
                    && realm.constant_strings.len() == p.constants.len())
                .then_some((&realm.constant_strings[..], realm.string_generation));
                let state = &mut realm.state;
                let mut inline = InlineReadsRaw::new(
                    &state.heap,
                    &state.attributes,
                    state.object_proto,
                    &mut realm.feedback,
                    body.site_row,
                    turn_strings,
                    #[cfg(debug_assertions)]
                    span_seeds,
                );
                let globals = &mut state.globals;
                let remaining = realm.remaining;
                let regs_slice = &mut realm.regs[base..];
                macro_rules! run_span {
                    ($regs:expr) => {{
                        let mut regs = $regs;
                        for (offset, &word) in slice.iter().enumerate() {
                            if offset == end {
                                used = end;
                                break;
                            }
                            pc += 1;
                            #[cfg(debug_assertions)]
                            counts::bump(&state.counts.ops[word.opcode() as usize], 1);
                            #[cfg(debug_assertions)]
                            if (seeded && word.seeded_general())
                                || (record_words && word.reads_record())
                            {
                                cold = Some(word);
                                used = offset + 1;
                                break;
                            }
                            match step::<FETCH, VALUE, OBJECT, _>(
                                word,
                                &mut regs,
                                globals,
                                &state.heap,
                                closure,
                                &p.constants,
                            ) {
                                Step::Next => continue,
                                Step::Jump(target) => {
                                    pc = target;
                                    used = offset + 1;
                                    break;
                                }
                                Step::Cold => {}
                            }
                            if word.rare() {
                                match step_rare::<FETCH, VALUE, _>(
                                    word,
                                    &mut regs,
                                    helpers,
                                    bitwise_enabled,
                                ) {
                                    Step::Next => continue,
                                    Step::Jump(target) => {
                                        pc = target;
                                        used = offset + 1;
                                        break;
                                    }
                                    Step::Cold => {}
                                }
                            }
                            let read = if word.loads_constant() {
                                inline.constant::<FETCH>(word, &p.constants)
                            } else {
                                let read = inline.execute::<FETCH, VALUE, OBJECT, _>(word, &regs);
                                #[cfg(debug_assertions)]
                                if read.is_some() {
                                    counts::bump(&state.counts.inline_reads, 1);
                                }
                                read
                            };
                            if let Some((dest, value, fuel)) = read {
                                if fuel > remaining - (offset as u64 + 1) - extra {
                                    realm.frames.last_mut().unwrap().pc = pc;
                                    spend_raw(realm, remaining)?;
                                    return Err(Failure::Limit(LimitKind::Fuel));
                                }
                                extra += fuel;
                                end = (span as u64).min(remaining - extra) as usize;
                                regs.set(dest, value);
                                continue;
                            }
                            cold = Some(word);
                            used = offset + 1;
                            break;
                        }
                    }};
                }
                if REGS {
                    run_span!(RawSliceRegs(regs_slice));
                } else {
                    run_span!(SafeRegs(regs_slice));
                }
                #[cfg(test)]
                {
                    realm.block_debits += 1;
                }
                spend_raw(realm, used as u64 + extra)?;
                let Some(word) = cold else { continue };
                realm.frames.last_mut().unwrap().pc = pc;
                if let Some([a, key, c, site_idx]) = word.packed_operands(Op::SetProp) {
                    let (obj, val) = if REGS {
                        let regs = &realm.regs[base..];
                        (
                            ops::reg_get(regs, a as usize),
                            ops::reg_get(regs, c as usize),
                        )
                    } else {
                        (realm.regs[base + a as usize], realm.regs[base + c as usize])
                    };
                    #[cfg(debug_assertions)]
                    let store_seeds = (
                        realm.seeded(counts::Seed::GeneralStores),
                        realm.seeded(counts::Seed::StoreUnchecked),
                        realm.seeded(counts::Seed::FeedbackRows),
                    );
                    if store_hit_values::<FETCH, VALUE, OBJECT>(
                        &mut realm.state,
                        &mut realm.feedback,
                        &mut realm.remaining,
                        #[cfg(test)]
                        realm.debit_scale,
                        #[cfg(debug_assertions)]
                        store_seeds,
                        obj,
                        val,
                        key,
                        site_idx,
                        body.site_row,
                    )? {
                        continue;
                    }
                }
                let inst = unpack_word::<FETCH>(body, word);
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.general[inst.op as usize], 1);
                break inst;
            };
            (inst, pc)
        };
        let scratch = realm.roots.len();
        let step = realm.execute(inst, host);
        realm.roots.truncate(scratch);
        let thrown = match step {
            Ok(Control::Next) => continue,
            Ok(Control::Return(value)) if !realm.special_return() => {
                let value = realm.constructor_result(value);
                let frame = realm.pop();
                if realm.frames.len() == boundary {
                    return Ok(value);
                }
                realm.store_call(frame.dest, Some(value))?;
                continue;
            }
            Ok(Control::Return(value)) => {
                let segment = match realm.pause.take() {
                    Some((frame, kind)) => Segment::Paused { frame, value, kind },
                    None => Segment::Returned(value),
                };
                match realm.return_segment(segment, host) {
                    Ok((dest, value)) => {
                        if realm.frames.len() == boundary {
                            if let Some(value) = value {
                                return Ok(value);
                            }
                        }
                        realm.store_call(dest, value)?;
                        continue;
                    }
                    Err(Failure::Thrown(message)) if realm.frames.len() > boundary => {
                        realm.thrown_value(&message)?
                    }
                    Err(failure) => return Err(failure),
                }
            }
            Ok(Control::Throw(value)) => value,
            Err(Failure::Thrown(message)) => realm.thrown_value(&message)?,
            Err(failure) => return Err(failure),
        };
        realm.record_throw_site(thrown, func, pc.saturating_sub(1));
        if let Some(value) = realm.unwind_throw(&p, boundary, thrown, host)? {
            return Ok(value);
        }
    }
}
