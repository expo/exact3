use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use wire::*;

pub struct Snapshot {
    _holder: heap::Holder,
    call_records: Vec<u8>,
    state: State,
    generations: Rc<Cell<u64>>,
}
#[cfg(test)]
impl Snapshot {
    pub(crate) fn holder_bytes(&self) -> usize {
        self._holder.bytes()
    }
    pub(crate) fn block(&self, v: V) -> *const u8 {
        self.state.heap.bytes(v).unwrap().as_ptr()
    }
}
pub(crate) fn take(r: &Realm) -> Checked<Snapshot> {
    if !r.thrown_values.is_empty() {
        return Err(Refusal::new(
            "ThrownHandle",
            "release outstanding thrown values or start the next turn before snapshotting",
        ));
    }
    require(
        !r.retired && !r.active && r.frames.is_empty() && r.jobs.is_empty(),
        "snapshot requires a live turn boundary",
    )?;
    if r.state.intl.is_some_and(crate::intl::is_rebound) {
        return Err(crate::intl::rebound());
    }
    let holder = r.state.heap.reserve_holder(r.state.table_bytes())?;
    let mut call_records = Vec::new();
    for (id, (v, sh)) in &r.state.calls {
        call_records.long(id.0);
        call_records.long(v.bits());
        write_shape(&mut call_records, sh, 0)?;
    }
    let mut state = r.state.clone();
    state.heap.unshare_mutable();
    Ok(Snapshot {
        _holder: holder,
        call_records,
        state,
        generations: r.generations.clone(),
    })
}
pub(crate) fn fork(s: &Snapshot) -> Checked<Realm> {
    let holder = s.state.heap.reserve_holder(s.state.table_bytes())?;
    let mut state = s.state.clone();
    state.heap.unshare_mutable();
    #[cfg(debug_assertions)]
    state.heap.apply_seed_alias_log();
    let mut realm = Realm::open(state, s.generations.clone())?;
    realm._holder = Some(holder);
    Ok(realm)
}

pub(super) fn write_shape(w: &mut Vec<u8>, s: &Shape, depth: u32) -> Checked<()> {
    require(depth <= 64, "shape depth")?;
    match s {
        Shape::Number => w.push(0),
        Shape::Bool => w.push(1),
        Shape::String => w.push(2),
        Shape::Unit => w.push(3),
        Shape::Option(s) => {
            seam::option_inner(s)?;
            w.push(4);
            write_shape(w, s, depth + 1)?
        }
        Shape::List(s) => {
            w.push(5);
            write_shape(w, s, depth + 1)?
        }
        Shape::Record(fields) => {
            w.push(6);
            w.word(fields.len() as u32);
            for (k, s) in fields {
                w.blob(k.as_bytes());
                write_shape(w, s, depth + 1)?
            }
        }
    }
    Ok(())
}
pub(super) fn shape(r: &mut Reader<'_>, depth: u32, room: &mut usize) -> Checked<Shape> {
    require(depth <= 64 && *room >= 32, "shape depth or size")?;
    *room -= 32;
    Ok(match r.byte()? {
        0 => Shape::Number,
        1 => Shape::Bool,
        2 => Shape::String,
        3 => Shape::Unit,
        4 => {
            let inner = shape(r, depth + 1, room)?;
            seam::option_inner(&inner)?;
            Shape::Option(Box::new(inner))
        }
        5 => Shape::List(Box::new(shape(r, depth + 1, room)?)),
        6 => {
            let mut fields = Vec::new();
            for _ in 0..r.word()? {
                let k = r.blob()?;
                require(k.len() <= *room, "field name length")?;
                *room -= k.len();
                fields.push((
                    std::str::from_utf8(k)
                        .map_err(|_| invalid("field name UTF-8"))?
                        .into(),
                    shape(r, depth + 1, room)?,
                ))
            }
            Shape::Record(fields)
        }
        _ => return Err(invalid("shape tag")),
    })
}
/// The envelope this build writes; it reads every version from 2. Each step's
/// additions are listed in LLP 1189's verification scope.
pub(crate) const SNAPSHOT_VERSION: u32 = 21;
fn legacy_slot(legacy: Option<u32>, slot: u32) -> usize {
    match legacy {
        Some(start) if (2..=4).contains(&slot) => (start + slot - 2) as usize,
        _ => slot as usize,
    }
}
fn has_growing_records(heap: &Heap) -> bool {
    heap.entries.iter().enumerate().any(|(id, entry)| {
        entry.occupied()
            && (entry.is_spare()
                || matches!(entry.kind, K::Map | K::Set)
                    && collections::Layout::read(heap.slice_by_id(id as u32).as_chunks::<8>().0)
                        .is_some_and(|layout| !layout.historical))
    })
}
fn has_extended_records(heap: &Heap) -> bool {
    let keyed = V::int(promises::KEYED_ELEMENT as i32).bits().to_le_bytes();
    heap.entries.iter().enumerate().any(|(id, entry)| {
        entry.occupied()
            && (entry.kind == K::ModuleNamespace
                || entry.kind == K::NativeFn && heap.slice_by_id(id as u32).starts_with(&keyed))
    })
}
pub(crate) fn encode(s: &Snapshot) -> EncodedSnapshot {
    let calls = &s.call_records;
    #[cfg(debug_assertions)]
    let seeded_state = s.state.heap.seed_alias_log.as_ref().and_then(|log| {
        if log.borrow().is_empty() {
            None
        } else {
            let mut st = s.state.clone();
            st.heap.apply_seed_alias_log();
            Some(st)
        }
    });
    #[cfg(debug_assertions)]
    let s = seeded_state.as_ref().unwrap_or(&s.state);
    #[cfg(not(debug_assertions))]
    let s = &s.state;
    let intl = s.intl.filter(|_| {
        s.program
            .as_ref()
            .is_some_and(|p| p.0.units & BuiltinUnit::Intl as u32 != 0)
    });
    let mut w = b"EXSN".to_vec();
    if s.heap.arena_mode {
        w.word(22);
        w.word(3);
    } else {
        let module_free = s.program.is_none() && s.heap.releases_slots;
        let layout = if intl.is_some() {
            20
        } else if has_extended_records(&s.heap) {
            19
        } else if has_growing_records(&s.heap) {
            18
        } else if !s.heap.bounds.is_empty() {
            17
        } else {
            16
        };
        w.word(if module_free {
            SNAPSHOT_VERSION
        } else {
            layout
        });
        w.word(2);
        if module_free {
            w.word(6);
            w.word(layout);
        }
    }
    let code = s.program.as_ref().map_or(&[][..], |p| p.0.wire.as_slice());
    w.extend(Sha256::digest(code));
    w.blob(code);
    if let Some(provider) = intl {
        w.extend(provider.image_id(crate::intl::intl_schedule(
            s.program.as_ref().unwrap().0.fuel_version,
        )));
    }
    w.long(s.inputs.clock_ms as u64);
    w.extend(s.inputs.random_seed);
    w.blob(s.inputs.locale.as_bytes());
    w.blob(s.inputs.time_zone.as_bytes());
    if intl.is_some() {
        w.blob(&s.inputs.time_zone_rules);
    }
    w.extend(s.random);
    w.long(s.random_position);
    w.long(s.limits.call_fuel);
    w.long(s.limits.task_fuel);
    for n in [s.threshold, s.fuel, s.next_request, s.next_call] {
        w.long(n)
    }
    s.shapes.encode(&mut w);
    if s.heap.arena_mode {
        s.heap.encode_v22(&mut w);
    } else {
        s.heap.encode(&mut w);
    }
    w.long(s.object_proto.bits());
    w.word(s.attributes.len() as u32);
    for (&id, row) in s.attributes.iter() {
        w.word(id);
        row.encode(&mut w)
    }
    let program = s.program.as_ref().map(|p| &p.0);
    let global_count = program.map_or(0, |p| p.wire_globals);
    let legacy = program.and_then(|p| p.legacy_slots());
    w.word(global_count);
    for slot in 0..global_count {
        let actual = legacy_slot(legacy, slot);
        w.long(s.globals[actual].bits());
    }
    w.word(s.shared.len() as u32);
    for v in &s.shared {
        w.long(v.bits());
    }
    w.word(s.pending.len() as u32);
    for (id, v) in &s.pending {
        w.long(id.0);
        w.long(v.bits())
    }
    w.word(s.calls.len() as u32);
    w.extend(calls);
    w.word(s.weak.len() as u32);
    for row in &s.weak {
        w.push(row.kind as u8);
        w.long(row.owner.bits());
        w.long(if row.kind == WeakKind::Cleanup {
            row.batch
        } else {
            row.key.bits()
        });
        w.long(row.value.bits());
    }
    w.word(s.views.len() as u32);
    for (&id, view) in &s.views {
        w.word(id);
        write_shape(&mut w, &view.layout.shape(), 0).expect("admitted layout");
        w.blob(&view.value.to_bytes());
    }
    w.long(s.function_proto.bits());
    w.long(s.function_ctor.bits());
    w.word(s.intrinsics.len() as u32);
    for (&id, &value) in &s.intrinsics {
        w.word(id);
        w.long(value.bits());
    }
    w.word(s.private.len() as u32);
    for (&owner, &bag) in &s.private {
        w.word(owner);
        w.long(bag.bits());
    }
    EncodedSnapshot {
        digest: Sha256::digest(&w).into(),
        bytes: w,
    }
}
fn value(r: &mut Reader<'_>, h: &Heap, k: Option<K>) -> Checked<V> {
    let v = V::word(r.long()?);
    h.valid(v)?;
    if let Some(k) = k {
        require(
            v.reference().is_some_and(|(kind, _)| kind == k),
            "incorrect reference kind",
        )?
    }
    Ok(v)
}
pub(super) const PROXY_REVOKE: i32 = 17;

fn snapshot_callable(v: V) -> bool {
    v.native().is_some()
        || v.typed_id().is_some()
        || matches!(
            v.reference(),
            Some((
                K::Closure | K::NativeFn | K::BuiltinFn | K::BoundFn | K::Class | K::Proxy,
                _
            ))
        )
}
pub(super) fn packed_bigint(bytes: &[u8]) -> bool {
    let (words, remainder) = bytes.as_chunks::<4>();
    let Some((sign, limbs)) = words.split_first() else {
        return false;
    };
    let sign = u32::from_le_bytes(*sign);
    remainder.is_empty() && sign <= 1 && limbs.last().map_or(sign == 0, |last| *last != [0; 4])
}

fn records(s: &mut State, version: u32) -> Checked<()> {
    let h = &s.heap;
    for (id, e) in h.entries.iter().enumerate() {
        if !e.occupied() {
            continue;
        }
        let v = V::handle(e.kind, id as u32);
        let b = h.bytes(v).map_err(|_| invalid("record location"))?;
        if e.kind == K::String {
            let count = string::Index::measure(b)?;
            require(
                s.charge()
                    .saturating_add(64usize.saturating_add(count.saturating_mul(4)))
                    <= s.limits.heap_bytes,
                "string index cap",
            )?;
            let idx = string::Index::build(b, count)?;
            let add = 64usize.saturating_add(count.saturating_mul(4));
            s.index_bytes = s
                .index_bytes
                .checked_add(add)
                .ok_or_else(|| invalid("string index cap"))?;
            s.tables_charge = s.tables_charge.saturating_add(add);
            s.strings.insert(id as u32, idx);
            continue;
        }
        if e.kind == K::ArrayBuffer {
            continue;
        }
        if e.kind == K::BigInt {
            require(version >= 14 && packed_bigint(b), "invalid BigInt record")?;
            continue;
        }
        require(b.len().is_multiple_of(8), "partial value word")?;
        let record = h.words(v).map_err(|_| invalid("record words"))?;
        let words = || record.clone();
        for word in words() {
            if !matches!(e.kind, K::Array | K::Map | K::Set) || word != V::HOLE {
                h.valid(word)?
            }
        }
        let n = b.len() / 8;
        let has = |w: V, k| w.reference().is_some_and(|(t, _)| t == k);
        let valid = match e.kind {
            K::Array if e.elements == ElementKind::Dictionary => {
                let mut it = words();
                let len = it
                    .next()
                    .and_then(Realm::index)
                    .ok_or_else(|| invalid("array length"))?;
                let mut seen = BTreeSet::new();
                let mut ok = true;
                while let Some(key) = it.next() {
                    ok &= Realm::index(key).is_some_and(|i| i < len && seen.insert(i))
                        && it.next().is_some_and(|v| v != V::HOLE);
                }
                ok
            }
            K::Array => words().all(|v| ElementKind::of(v) <= e.elements),
            K::Object => {
                let mut names = BTreeSet::new();
                let mut symbols = BTreeSet::new();
                let mut fields = words();
                let tag = fields
                    .next()
                    .and_then(V::as_number)
                    .ok_or_else(|| invalid("shape id"))?;
                require(
                    tag >= 0. && tag <= u32::MAX as f64 && tag.fract() == 0.,
                    "shape id",
                )?;
                let id = shape::ShapeId(tag as u32);
                if id != shape::DICTIONARY {
                    let count = s.shapes.count(id).ok_or_else(|| invalid("unknown shape"))?;
                    require(
                        n == 1 + count.min(shape::INLINE) + usize::from(count > shape::INLINE),
                        "inline slot count",
                    )?;
                    if count > shape::INLINE {
                        let slots = words().last().ok_or_else(|| invalid("overflow slots"))?;
                        require(
                            has(slots, K::Slots)
                                && h.bytes(slots).map_err(|_| invalid("overflow slots"))?.len() / 8
                                    == count - shape::INLINE,
                            "overflow layout",
                        )?;
                    }
                    continue;
                }
                let mut valid = n % 2 == 1;
                while let Some(w) = fields.next() {
                    fields.next();
                    valid &= (has(w, K::String)
                        && names.insert(h.bytes(w).map_err(|_| invalid("property name"))?))
                        || (has(w, K::Symbol) && symbols.insert(w.bits()));
                }
                valid
            }
            K::Class => {
                (n == 3 || version >= 8 && n == 5)
                    && words().next().is_some_and(|v| {
                        v == V::UNDEFINED
                            || has(v, K::Closure)
                            || matches!(v.native(), Some(("errors", _)))
                    })
                    && words().nth(1).is_some_and(|v| {
                        v == V::NULL
                            || has(v, K::Class)
                            || n == 5 && (v == V::UNDEFINED || snapshot_callable(v))
                    })
                    && words().nth(2).is_some_and(|v| has(v, K::Instance))
                    && words()
                        .nth(3)
                        .is_none_or(|v| v == V::UNDEFINED || has(v, K::Closure))
                    && words()
                        .nth(4)
                        .is_none_or(|v| v == V::UNDEFINED || has(v, K::Object))
            }
            K::Instance => {
                n == 2
                    && words().next().is_some_and(|v| has(v, K::Object))
                    && words()
                        .nth(1)
                        .is_some_and(|v| v == V::NULL || v.is_object())
            }
            K::Proxy => {
                let mut fields = words();
                version >= 13
                    && n == 3
                    && match (fields.next(), fields.next(), fields.next()) {
                        (Some(target), Some(handler), Some(flags)) => {
                            matches!(Realm::index(flags), Some(0 | 1 | 3))
                                && (target.is_object() && handler.is_object()
                                    || target == V::UNDEFINED && handler == V::UNDEFINED)
                        }
                        _ => false,
                    }
            }
            K::Getter => {
                (n == 1 || n == 2) && words().all(|v| v == V::UNDEFINED || snapshot_callable(v))
            }
            K::Date => {
                version >= 15
                    && n == 1
                    && words().next().and_then(V::as_number).is_some_and(|n| {
                        n.is_nan()
                            || n.abs() <= 8.64e15
                                && n == n.trunc()
                                && n.to_bits() != (-0.0_f64).to_bits()
                    })
            }
            K::ModuleNamespace => {
                let mut fields = words();
                version >= 19
                    && n >= 2
                    && n.is_multiple_of(2)
                    && fields.next().is_some_and(|v| has(v, K::Symbol))
                    && fields.next().is_some_and(|v| has(v, K::String))
                    && (0..(n - 2) / 2).all(|_| {
                        fields.next().is_some_and(|v| has(v, K::String))
                            && fields
                                .next()
                                .and_then(Realm::index)
                                .is_some_and(|slot| (5..s.globals.len()).contains(&slot))
                    })
            }
            K::Symbol => n == 1 && words().next().is_some_and(|v| has(v, K::String)),
            K::Generator if version >= 9 => {
                n == 3
                    && matches!(words().next().and_then(Realm::index), Some(0 | 2))
                    && if words().next() == Some(V::int(0)) {
                        words().nth(1).is_some_and(|v| has(v, K::Suspended))
                    } else {
                        words().nth(1) == Some(V::UNDEFINED)
                    }
                    && words().nth(2).is_some_and(V::is_object)
            }
            K::Suspended if version >= 9 => {
                let closure = record.clone().next().filter(|&v| has(v, K::Closure));
                let function = closure
                    .and_then(|v| h.words(v).ok()?.next())
                    .and_then(Realm::index)
                    .and_then(|i| s.program.as_ref()?.0.functions.get(i));
                let mut fields = words().skip(1);
                let pc = fields.next().and_then(Realm::index);
                let argc = fields.next().and_then(Realm::index);
                let destination = fields.next();
                function.is_some_and(|function| {
                    let registers = function.registers as usize;
                    pc.is_some_and(|pc| pc < function.code.len())
                        && argc.is_some_and(|argc| {
                            registers.checked_add(if function.preserve_args { argc } else { 0 })
                                == n.checked_sub(4)
                        })
                        && destination.is_some_and(|value| {
                            value == V::UNDEFINED
                                || Realm::index(value).is_some_and(|d| d < registers)
                        })
                })
            }
            K::IteratorRecord if version >= 9 => {
                (n == 4 || version >= 10 && n == 5 && words().nth(4) == Some(V::bool(true)))
                    && words().nth(3).is_some_and(|v| v.as_bool().is_some())
                    && words().nth(2).is_some_and(|v| {
                        if v == V::UNDEFINED {
                            words().next().is_some_and(V::is_object)
                        } else {
                            Realm::index(v).is_some() && words().nth(1) == Some(V::UNDEFINED)
                        }
                    })
            }
            K::AsyncRequest if version >= 10 => {
                n == 4
                    && words()
                        .next()
                        .and_then(Realm::index)
                        .is_some_and(|mode| mode <= 2)
                    && words().nth(2).is_some_and(|v| has(v, K::Promise))
                    && words()
                        .nth(3)
                        .is_some_and(|v| v == V::UNDEFINED || has(v, K::AsyncRequest))
            }
            K::AsyncGenerator if version >= 10 => {
                let status = words().next().and_then(Realm::index);
                let frame = words().nth(1);
                let head = words().nth(3);
                let tail = words().nth(4);
                n == 5
                    && words().nth(2).is_some_and(V::is_object)
                    && match status {
                        Some(0) => frame.is_some_and(|v| has(v, K::Suspended)),
                        Some(1) => {
                            head.is_some_and(|v| has(v, K::AsyncRequest))
                                && frame.is_some_and(|v| v == V::UNDEFINED || has(v, K::Suspended))
                        }
                        Some(2) => frame == Some(V::UNDEFINED),
                        _ => false,
                    }
                    && ((head == Some(V::UNDEFINED) && tail == Some(V::UNDEFINED))
                        || head.is_some_and(|v| has(v, K::AsyncRequest))
                            && tail.is_some_and(|v| has(v, K::AsyncRequest)))
            }
            K::Cell => n == 1,
            K::Slots => n > 0 && n <= 64 - shape::INLINE,
            K::TypedArray => {
                let mut fields = words();
                let buf = fields.next().ok_or_else(|| invalid("view buffer"))?;
                let mut index = || {
                    fields
                        .next()
                        .and_then(V::as_number)
                        .filter(|&n| n >= 0. && n <= u32::MAX as f64 && n.fract() == 0.)
                        .map(|x| x as u32)
                        .ok_or_else(|| invalid("view index"))
                };
                let kind = index()?.try_into().map_err(|_| invalid("view kind"))?;
                let offset = index()?;
                let length = index()?;
                let tracking = length == u32::MAX;
                let view = BufferView {
                    buffer: buf,
                    kind,
                    offset,
                    length: if tracking { 0 } else { length },
                    tracking,
                };
                let e = h.get(buf).map_err(|_| invalid("view backing"))?;
                let max = buf
                    .handle_id(K::ArrayBuffer)
                    .and_then(|id| h.bounds.get(&id)?.max);
                n == 4
                    && e.kind == K::ArrayBuffer
                    && (!tracking || version >= 17 && max.is_some())
                    && s.typed.is_some_and(|p| {
                        let maximum = max.map_or_else(
                            || h.bytes(buf).map_or(0, <[u8]>::len),
                            |max| max as usize,
                        );
                        p.valid(view, maximum, e.detached())
                    })
            }
            K::Closure => {
                let f = words().next().and_then(V::as_number);
                f.filter(|&i| i >= 0. && i <= u32::MAX as f64 && i.fract() == 0.)
                    .and_then(|i| s.program.as_ref()?.0.functions.get(i as usize))
                    .is_some_and(|f| {
                        let offset = 1 + f.captures as usize;
                        if n == offset {
                            return true;
                        }
                        let mut field = words().skip(offset);
                        n == offset + functions::FUNCTION_FIELDS
                            && field
                                .next()
                                .is_some_and(|v| v == V::UNDEFINED || has(v, K::Object))
                            && field
                                .next()
                                .is_some_and(|v| v == V::UNDEFINED || has(v, K::String))
                            && field.next().and_then(Realm::index).is_some()
                            && field
                                .next()
                                .is_some_and(|v| v == V::UNDEFINED || has(v, K::String))
                            && field.next().and_then(V::as_bool).is_some()
                    })
            }
            K::BuiltinFn => {
                n == 2
                    && words().next().is_some_and(|v| {
                        v.native().is_some()
                            || v.typed_id().is_some()
                            || version >= 20 && v.intl_id().is_some()
                    })
                    && words().nth(1).is_some_and(|v| has(v, K::Object))
            }
            K::Enumeration if version >= 7 => {
                let mut words = words();
                let cursor = words.next().and_then(Realm::index);
                let seen = words.next().and_then(Realm::index);
                if let (Some(cursor), Some(seen)) = (cursor, seen) {
                    let tail = n.saturating_sub(enumeration::HEADER);
                    if seen <= tail
                        && (tail - seen).is_multiple_of(enumeration::CANDIDATE)
                        && cursor <= (tail - seen) / enumeration::CANDIDATE
                        && words.by_ref().take(seen).all(|v| v.as_bool().is_some())
                    {
                        words
                            .enumerate()
                            .all(|(i, v)| match i % enumeration::CANDIDATE {
                                0 => !matches!(v, V::NULL | V::UNDEFINED),
                                1 => has(v, K::String),
                                2 => Realm::index(v).is_some_and(|group| group < seen),
                                _ => {
                                    v == V::UNDEFINED
                                        || Realm::index(v)
                                            .is_some_and(|slot| slot >= 2 && slot % 2 == 0)
                                }
                            })
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            K::PrimitiveBox => {
                n == 2
                    && words().next().is_some_and(|v| {
                        v.as_number().is_some()
                            || v.as_bool().is_some()
                            || has(v, K::String)
                            || has(v, K::Symbol)
                            || version >= 14 && has(v, K::BigInt)
                    })
                    && words().nth(1).is_some_and(|v| has(v, K::Object))
            }
            K::BoundFn => {
                n >= 3
                    && words().next().is_some_and(snapshot_callable)
                    && words().nth(2).is_some_and(|v| has(v, K::Object))
            }
            K::Map | K::Set => {
                let words = b.as_chunks::<8>().0;
                collections::Layout::read(words).is_some_and(|layout| {
                    (version >= 18 || layout.historical) && layout.valid(words)
                })
            }
            K::Iterator => {
                let target = words().next().unwrap_or(V::HOLE);
                n == 3
                    && match words().nth(1).and_then(Realm::index) {
                        Some(0..=2) => {
                            has(target, K::Map)
                                || has(target, K::Set)
                                || (target == V::UNDEFINED && s.views.contains_key(&(id as u32)))
                        }
                        Some(3) => true,
                        Some(4 | 5) => version >= 16,
                        Some(6) => version >= 16 && has(target, K::String),
                        _ => false,
                    }
                    && words().nth(2).and_then(collections::position).is_some()
            }
            K::NativeFn if words().next() == Some(V::int(PROXY_REVOKE)) => {
                version >= 13 && n == 2 && words().nth(1).is_some_and(|v| has(v, K::Proxy))
            }
            K::NativeFn => {
                (version >= 10
                    || words()
                        .next()
                        .and_then(Realm::index)
                        .is_some_and(|tag| tag <= 8))
                    && crate::promises::valid_record(
                        words().collect::<Vec<_>>().as_slice(),
                        version,
                    )
            }
            K::WeakMap | K::WeakSet | K::WeakRef => n == 0,
            K::FinalizationRegistry => n == 1 && words().next().is_some_and(|v| has(v, K::Closure)),
            K::Promise => {
                let status = words().next().and_then(V::as_number);
                n >= 2
                    && n.is_multiple_of(2)
                    && match status {
                        Some(0. | 3.) => {
                            (if status == Some(0.) {
                                words().nth(1) == Some(V::UNDEFINED)
                            } else {
                                words().nth(1).is_some_and(|v| has(v, K::Promise))
                            }) && {
                                let mut reactions = words().skip(2);
                                let mut valid = true;
                                while let Some(callback) = reactions.next() {
                                    let target = reactions.next().unwrap();
                                    let continuation = version >= 10
                                        && has(callback, K::NativeFn)
                                        && h.words(callback)
                                            .ok()
                                            .and_then(|mut words| words.next())
                                            .and_then(Realm::index)
                                            .is_some_and(|tag| {
                                                (9..=13).contains(&tag)
                                                    || version >= 19 && (4..=6).contains(&tag)
                                            });
                                    valid &= (callback == V::UNDEFINED
                                        || snapshot_callable(callback))
                                        && (has(target, K::Promise)
                                            || continuation && target == V::UNDEFINED);
                                }
                                valid
                            }
                        }
                        Some(1. | 2.) => n == 2,
                        _ => false,
                    }
            }
            _ => false,
        };
        if !valid {
            // The refusal names the record kind, so an image that does not
            // restore says which layout refused it.
            return Err(invalid(&format!("invalid record layout ({:?})", e.kind)));
        }
    }
    Ok(())
}
pub(crate) fn restore(
    encoded: &EncodedSnapshot,
    mut limits: Limits,
    inputs: Option<SessionInputs>,
    generations: Rc<Cell<u64>>,
    providers: Providers,
) -> Checked<Realm> {
    let Providers {
        typed,
        regexp,
        bigint,
        normalizer,
        intl,
    } = providers;
    require(
        <[u8; 32]>::from(Sha256::digest(&encoded.bytes)) == encoded.digest,
        "snapshot digest",
    )?;
    let mut r = Reader(&encoded.bytes);
    require(r.take(4)? == b"EXSN", "snapshot magic")?;
    let version = r.word()?;
    let page_abi = r.word()?;
    let is_arena = version == 22;
    require(
        if is_arena {
            page_abi == 3
        } else {
            (2..=SNAPSHOT_VERSION).contains(&version) && page_abi == 2
        },
        "snapshot format or page ABI",
    )?;
    let explicit_schedule = if version == 21 {
        let schedule = r.word()?;
        require(schedule == 6, "module-free fuel schedule")?;
        Some(schedule)
    } else {
        None
    };
    let version = if explicit_schedule.is_some() {
        let layout = r.word()?;
        require((16..=19).contains(&layout), "module-free record layout")?;
        layout
    } else {
        version
    };
    let digest = r.array::<32>()?;
    let code = r.blob()?;
    require(
        digest == <[u8; 32]>::from(Sha256::digest(code)),
        "embedded bytecode digest",
    )?;
    require(
        explicit_schedule.is_none() || code.is_empty(),
        "module-free envelope",
    )?;
    let program = if code.is_empty() {
        None
    } else {
        let mask = verify::LINKED
            | if bigint.is_some() {
                BuiltinUnit::BigInt as u32
            } else {
                0
            }
            | if normalizer.is_some() {
                BuiltinUnit::Normalize as u32
            } else {
                0
            }
            | if intl.is_some() {
                BuiltinUnit::Intl as u32
            } else {
                0
            };
        let code = verify::verify_checkpoint_bytecode(code, mask)?;
        if code.0.units & BuiltinUnit::TypedArrays as u32 != 0 && typed.is_none() {
            return Err(typed::unlinked());
        }
        if code.0.units & BuiltinUnit::RegExp as u32 != 0 {
            require(version >= 16, "invalid record layout")?;
            crate::regexp::admit(code.0.units, regexp)?;
        }
        Some(code)
    };
    let has_intl = program
        .as_ref()
        .is_some_and(|p| p.0.units & BuiltinUnit::Intl as u32 != 0);
    require(
        is_arena || has_intl == (version >= 20),
        "Intl snapshot layout",
    )?;
    if has_intl {
        let schedule = crate::intl::intl_schedule(program.as_ref().unwrap().0.fuel_version);
        let expected = intl.ok_or_else(crate::intl::unlinked)?.image_id(schedule);
        require(r.array::<32>()? == expected, "Intl data identity")?;
    }
    let recorded = SessionInputs {
        clock_ms: r.long()? as i64,
        random_seed: r.array()?,
        locale: r.text()?,
        time_zone: r.text()?,
        time_zone_rules: if has_intl {
            r.blob()?.to_vec()
        } else {
            Vec::new()
        },
    };
    let random = r.array()?;
    let random_position = r.long()?;
    let (call, task) = (r.long()?, r.long()?);
    if inputs.is_none() {
        if call > limits.call_fuel || task > limits.task_fuel {
            return Err(Refusal::new("CheckpointLimits", format!(
                "checkpoint requires Limits::call_fuel >= {call} and Limits::task_fuel >= {task}, supplied {} and {}. Raise the supplied limits to reopen it",
                limits.call_fuel, limits.task_fuel
            )));
        }
        limits.call_fuel = call;
        limits.task_fuel = task;
    }
    let threshold = r.long()?;
    let fuel = r.long()?;
    let next_request = r.long()?;
    let next_call = r.long()?;
    require(
        threshold >= 256 << 10
            && (is_arena || threshold.is_power_of_two())
            && next_request != 0
            && next_call != 0,
        "collector or identity counters",
    )?;
    let schedule = program.as_ref().map_or(
        explicit_schedule.unwrap_or(if is_arena { 10 } else { 5 }),
        |p| p.0.fuel_version,
    );
    let shapes = shape::Shapes::decode(&mut r, limits.heap_bytes, schedule)?;
    let heap = if is_arena {
        Heap::decode_v22(&mut r, limits)?
    } else {
        Heap::decode(&mut r, limits, version, schedule)?
    };
    shapes.check_symbols(&heap)?;
    let object_proto = value(&mut r, &heap, None)?;
    require(
        object_proto == V::NULL
            || object_proto
                .reference()
                .is_some_and(|(k, _)| k == K::Object),
        "object prototype",
    )?;
    let mut s = State {
        object_proto,
        function_proto: V::NULL,
        function_ctor: V::NULL,
        intrinsics: BTreeMap::new(),
        private: BTreeMap::new(),
        typed,
        regexp,
        bigint,
        normalizer,
        intl,
        layouts: shapes.layouts(program.as_ref())?,
        shapes,
        attributes: Default::default(),
        #[cfg(debug_assertions)]
        counts: Default::default(),
        attr_bytes: 0,
        views: BTreeMap::new(),
        view_bytes: 0,
        limits,
        inputs: recorded,
        random,
        random_position,
        threshold,
        fuel,
        next_request,
        next_call,
        heap,
        program,
        globals: vec![],
        shared: vec![],
        strings: BTreeMap::new(),
        index_bytes: 0,
        weak: vec![],
        pending: BTreeMap::new(),
        calls: BTreeMap::new(),
        call_shapes: 0,
        tables_charge: 0,
    };
    s.sync_tables_charge();
    for _ in 0..r.word()? {
        let id = r.word()?;
        let e = s
            .heap
            .entries
            .get(id as usize)
            .filter(|e| e.occupied())
            .ok_or_else(|| invalid("attribute owner"))?;
        let record = V::handle(e.kind, id);
        let bytes = s
            .heap
            .bytes(record)
            .map_err(|_| invalid("attribute layout"))?;
        let size = if e.kind == K::Object {
            let shape = s
                .heap
                .words(record)
                .map_err(|_| invalid("attribute owner"))?
                .next()
                .and_then(Realm::index)
                .ok_or_else(|| invalid("shape"))?;
            if shape as u32 == shape::DICTIONARY.0 {
                bytes.len() / 8
            } else {
                s.shapes
                    .count(shape::ShapeId(shape as u32))
                    .ok_or_else(|| invalid("shape"))?
                    * 2
                    + 1
            }
        } else {
            bytes.len() / 8
        };
        let row = properties::Attributes::decode(
            &mut r,
            size,
            limits.heap_bytes.saturating_sub(s.charge()),
        )?;
        if let Some(p) = row.prototype {
            s.heap.valid(p)?;
            require(p == V::NULL || p.is_object(), "prototype object")?;
        }
        if let Some(own) = row.own {
            s.heap.valid(own)?;
            require(
                version >= 5 && own.handle_id(K::Object).is_some() && e.kind != K::Object,
                "object property storage",
            )?;
        }
        s.attr_bytes = s
            .attr_bytes
            .checked_add(row.charge())
            .ok_or_else(|| invalid("descriptor charge"))?;
        s.tables_charge = s.tables_charge.saturating_add(row.charge());
        require(
            s.attributes.insert(id, row).is_none(),
            "duplicate attribute row",
        )?;
        s.heap.set_side(id, heap::SIDE_ATTR);
    }

    // Every record is decoded, so each map and set key's contents can be
    // read: a live row its key's probe sequence does not reach is refused.
    for (id, entry) in s.heap.entries.iter().enumerate() {
        if !entry.occupied() || !matches!(entry.kind, K::Map | K::Set) {
            continue;
        }
        let words = s.heap.slice_by_id(id as u32).as_chunks::<8>().0;
        let contents = |key: V| {
            [K::String, K::BigInt]
                .iter()
                .find_map(|&k| key.handle_id(k).and_then(|_| s.heap.bytes(key).ok()))
        };
        require(
            collections::Layout::read(words).is_some_and(|l| l.reachable(words, contents)),
            "collection index",
        )
        .map_err(|e| Refusal::new(&e.code, &format!("{} (record {id})", e.message)))?;
    }
    let room = |s: &mut State| {
        s.sync_tables_charge();
        limits
            .heap_bytes
            .checked_sub(s.charge())
            .ok_or_else(|| invalid("checkpoint exceeds heap cap"))
    };
    let n = r.word()? as usize;
    let program = s.program.as_ref().map(|p| &p.0);
    let globals = program.map_or(0, |p| p.globals as usize);
    let wire_globals = program.map_or(0, |p| p.wire_globals as usize);
    let legacy = program.and_then(|p| p.legacy_slots());
    require(
        n == wire_globals && globals <= room(&mut s)? / 8,
        "global table length",
    )?;
    s.globals.resize(globals, V::UNDEFINED);
    for slot in 0..n {
        s.globals[legacy_slot(legacy, slot as u32)] = value(&mut r, &s.heap, None)?;
    }
    let n = r.word()? as usize;
    require(n <= room(&mut s)? / 8, "buffer table length")?;
    let mut identities = BTreeSet::new();
    for _ in 0..n {
        let buf = value(&mut r, &s.heap, Some(K::ArrayBuffer))?;
        require(identities.insert(buf.bits()), "duplicate shared buffer")?;
        s.shared.push(buf)
    }
    let mut prev = 0;
    for _ in 0..r.word()? {
        require(room(&mut s)? >= 64, "request table cap")?;
        let id = r.long()?;
        require(id > prev && id < next_request, "request id")?;
        prev = id;
        let p = value(&mut r, &s.heap, Some(K::Promise))?;
        require(identities.insert(p.bits()), "duplicate request promise")?;
        s.pending.insert(RequestId(id), p);
    }
    prev = 0;
    for _ in 0..r.word()? {
        let available = room(&mut s)?
            .checked_sub(96)
            .ok_or_else(|| invalid("call table cap"))?;
        let id = r.long()?;
        require(id > prev && id < next_call, "call id")?;
        prev = id;
        let v = value(&mut r, &s.heap, Some(K::Promise))?;
        let mut left = available;
        let sh = shape(&mut r, 0, &mut left)?;
        s.call_shapes += available - left;
        s.calls.insert(CallId(id), (v, sh));
    }
    let n = r.word()? as usize;
    require(n <= room(&mut s)? / 40, "weak table length")?;
    let mut batches = BTreeSet::new();
    let mut weak_keys = BTreeSet::new();
    for _ in 0..n {
        let (kind, owner_kind) = match r.byte()? {
            0 => (WeakKind::Map, K::WeakMap),
            1 => (WeakKind::Set, K::WeakSet),
            2 => (WeakKind::Ref, K::WeakRef),
            3 => (WeakKind::Registration, K::FinalizationRegistry),
            4 => (WeakKind::Cleanup, K::Closure),
            _ => return Err(invalid("weak entry kind")),
        };
        let owner = value(&mut r, &s.heap, Some(owner_kind))?;
        let (batch, key) = if kind == WeakKind::Cleanup {
            let id = r.long()?;
            require(id > 0 && id <= n as u64, "cleanup batch")?;
            batches.insert(id);
            (id, V::UNDEFINED)
        } else {
            let key = value(&mut r, &s.heap, None)?;
            require(
                key.is_object() || key.reference().is_some_and(|(k, _)| k == K::Symbol),
                "weak key",
            )?;
            (0, key)
        };
        let val = value(&mut r, &s.heap, None)?;
        let fields = match kind {
            WeakKind::Map | WeakKind::Set => {
                weak_keys.insert((owner.bits(), key.bits()))
                    && (kind != WeakKind::Set || val == V::UNDEFINED)
            }
            WeakKind::Ref => weak_keys.insert((owner.bits(), 0)) && val == V::UNDEFINED,
            WeakKind::Registration => key != val,
            WeakKind::Cleanup => true,
        };
        require(fields, "invalid weak table entry")?;
        s.weak.push(WeakRow {
            batch,
            kind,
            owner,
            key,
            value: val,
        })
    }
    require(
        batches
            .into_iter()
            .enumerate()
            .all(|(i, b)| b == i as u64 + 1),
        "cleanup batch order",
    )?;
    if version >= 3 {
        for _ in 0..r.word()? {
            let id = r.word()?;
            let room = room(&mut s)?;
            let mut left = room.checked_sub(64).ok_or_else(|| invalid("view cap"))?;
            let shape = shape(&mut r, 0, &mut left)?;
            let layout =
                views::Layout::build(&shape, &mut |id, key| s.shapes.declared_edge(id, key))?;
            let bytes = r.blob()?;
            let mut preflight = Reader(bytes);
            scan_plan(&mut preflight, 0, &mut left)?;
            preflight.end()?;
            let v =
                exact_plan::Value::from_bytes(bytes).map_err(|_| invalid("invalid plan view"))?;
            views::retained(&v, &layout, &mut || Ok(())).map_err(|_| invalid("view field type"))?;
            let kind = s
                .heap
                .entries
                .get(id as usize)
                .filter(|e| e.occupied())
                .ok_or_else(|| invalid("view owner"))?
                .kind;
            let handle = V::handle(kind, id);
            let words = s
                .heap
                .words(handle)
                .map_err(|_| invalid("view owner layout"))?;
            match (&*layout, kind) {
                (views::Layout::Record(shape, fields), K::Object) => {
                    require(
                        words.clone().next().and_then(Realm::index) == Some(shape.0 as usize),
                        "record view shape",
                    )?;
                    if *shape == shape::DICTIONARY {
                        let keys = words.clone().skip(1).step_by(2);
                        require(keys.clone().count() == fields.len(), "dictionary view size")?;
                        for (k, (name, _)) in keys.zip(fields) {
                            require(
                                k.reference().is_some_and(|(t, _)| t == K::String)
                                    && s.heap.bytes(k).is_ok_and(|b| b == name.as_bytes()),
                                "dictionary view key",
                            )?;
                        }
                    }
                }
                (views::Layout::List(row), K::Iterator) => require(
                    matches!(&**row, views::Layout::Record(..))
                        && words.clone().next() == Some(V::UNDEFINED),
                    "cursor layout",
                )?,
                _ => return Err(invalid("plan view kind")),
            }
            let charge = room - left;
            require(
                charge <= room
                    && s.views
                        .insert(
                            id,
                            views::View {
                                value: v,
                                layout,
                                charge,
                            },
                        )
                        .is_none(),
                "view cap or duplicate",
            )?;
            s.view_bytes += charge;
            drop(words);
            s.heap.set_side(id, heap::SIDE_VIEW);
        }
    }
    if version >= 4 {
        s.function_proto = value(&mut r, &s.heap, None)?;
        s.function_ctor = value(&mut r, &s.heap, None)?;
        require(
            (s.function_proto == V::NULL && s.function_ctor == V::NULL)
                || (s.function_proto.handle_id(K::BuiltinFn).is_some()
                    && s.function_ctor.handle_id(K::BuiltinFn).is_some()),
            "function intrinsic roots",
        )?;
    }
    if version >= 5 {
        let count = r.word()? as usize;
        // The table holds what the realm registered; the image's own size bounds its length.
        require(count <= room(&mut s)? / 24, "intrinsic table length")?;
        let mut previous = None;
        for _ in 0..count {
            let id = r.word()?;
            require(
                id < (1 << 19) && previous.is_none_or(|last| id > last),
                "intrinsic identity order",
            )?;
            let intrinsic = value(&mut r, &s.heap, None)?;
            require(
                intrinsic.is_object() && intrinsic.reference().is_some(),
                "intrinsic object",
            )?;
            s.intrinsics.insert(id, intrinsic);
            previous = Some(id);
        }
    }
    if version >= 8 {
        let count = r.word()? as usize;
        require(count <= room(&mut s)? / 24, "private storage length")?;
        let mut previous = None;
        for _ in 0..count {
            let id = r.word()?;
            require(
                previous.is_none_or(|last| id > last),
                "private storage order",
            )?;
            let owner = s
                .heap
                .entries
                .get(id as usize)
                .filter(|e| e.occupied())
                .ok_or_else(|| invalid("private storage owner"))?;
            require(
                V::handle(owner.kind, id).is_object(),
                "private storage receiver",
            )?;
            let bag = value(&mut r, &s.heap, Some(K::Object))?;
            s.private.insert(id, bag);
            s.heap.set_side(id, heap::SIDE_PRIVATE);
            s.attr_bytes += 24;
            previous = Some(id);
        }
    }
    s.sync_tables_charge();
    records(&mut s, version)?;
    // Older module initializers retained the error classes in global slots.
    if version <= 7 {
        for &global in &s.globals {
            if let Some(key) = errors::intrinsic_identity(&s.heap, global) {
                s.intrinsics.entry(key).or_insert(global);
            }
        }
    }
    validate_prototypes(&s)?;
    r.end()?;
    if let Some(i) = inputs {
        s.random = i.random_seed;
        s.random_position = 0;
        s.inputs = i
    }
    if let (true, Some(provider)) = (has_intl, intl) {
        provider
            .admit(&s.inputs)
            .map_err(|why| Refusal::new("intl.session", why))?;
    }
    room(&mut s)?;
    // Opening the decoded shape table starts a new generation with empty feedback.
    let mut realm = Realm::open(s, generations)?;
    realm.validate_intl_states()?;
    Ok(realm)
}

// Only an encoded override can introduce a new edge from an ordinary object.
fn validate_prototypes(s: &State) -> Checked<()> {
    let mut verified = BTreeSet::new();
    // Every chain that does not end at the standard prototypes starts at an
    // object with an attribute row naming its prototype, or at a class, whose
    // word 1 is its parent.
    let overridden = s
        .attributes
        .iter()
        .filter(|(_, row)| row.prototype.is_some())
        .map(|(&owner, _)| owner);
    let classes = s.heap.entries.iter().enumerate().filter_map(|(id, entry)| {
        (entry.occupied() && entry.kind == K::Class).then_some(id as u32)
    });
    let owners: Vec<u32> = overridden.chain(classes).collect();
    for owner in owners {
        let mut path = BTreeSet::new();
        let entry = s
            .heap
            .entries
            .get(owner as usize)
            .filter(|e| e.occupied())
            .ok_or_else(|| invalid("prototype owner"))?;
        let mut obj = V::handle(entry.kind, owner);
        while let Some((kind, id)) = obj.reference() {
            if verified.contains(&id) {
                break;
            }
            require(path.insert(id), "prototype cycle")?;
            obj = if kind == K::Instance {
                s.heap
                    .words(obj)
                    .map_err(|_| invalid("instance"))?
                    .nth(1)
                    .ok_or_else(|| invalid("instance prototype"))?
            } else if let Some(p) = s.attributes.get(&id).and_then(|row| row.prototype) {
                p
            } else if kind == K::Class {
                match s.heap.words(obj).ok().and_then(|mut words| words.nth(1)) {
                    Some(parent) if parent.reference().is_some() => parent,
                    _ => s.function_proto,
                }
            } else if snapshot_callable(obj) {
                s.function_proto
            } else if obj == s.object_proto {
                V::NULL
            } else {
                s.object_proto
            };
        }
        verified.append(&mut path);
    }
    Ok(())
}

// Bound each decoded value cell before asking the plan codec to allocate it.
fn scan_plan(r: &mut Reader<'_>, depth: u32, left: &mut usize) -> Checked<()> {
    require(depth <= 64 && *left >= 32, "view depth or cap")?;
    *left -= 32;
    match r.byte()? {
        0 => {
            r.long()?;
        }
        1 => {
            require(r.byte()? < 2, "plan boolean")?;
        }
        2 => {
            let n = r.blob()?.len();
            *left = left
                .checked_sub(n)
                .ok_or_else(|| invalid("view text cap"))?;
        }
        3 | 4 => {}
        5 => scan_plan(r, depth + 1, left)?,
        6 | 7 => {
            *left = left
                .checked_sub(16)
                .ok_or_else(|| invalid("view collection cap"))?;
            let n = r.word()? as usize;
            require(n <= *left / 32, "view count")?;
            for _ in 0..n {
                scan_plan(r, depth + 1, left)?;
            }
        }
        _ => return Err(invalid("plan value tag")),
    }
    Ok(())
}
