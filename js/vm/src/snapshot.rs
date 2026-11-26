use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use wire::*;

pub struct Snapshot {
    state: State,
    generations: Rc<Cell<u64>>,
}
pub(crate) fn take(r: &Realm) -> Checked<Snapshot> {
    require(
        !r.retired && !r.active && r.frames.is_empty() && r.jobs.is_empty(),
        "snapshot requires a live turn boundary",
    )?;
    Ok(Snapshot {
        state: r.state.clone(),
        generations: r.generations.clone(),
    })
}
pub(crate) fn fork(s: &Snapshot) -> Checked<Realm> {
    Realm::open(s.state.clone(), s.generations.clone())
}

fn write_shape(w: &mut Vec<u8>, s: &Shape) {
    match s {
        Shape::Number => w.push(0),
        Shape::Bool => w.push(1),
        Shape::String => w.push(2),
        Shape::Unit => w.push(3),
        Shape::Option(s) => {
            w.push(4);
            write_shape(w, s)
        }
        Shape::List(s) => {
            w.push(5);
            write_shape(w, s)
        }
        Shape::Record(fields) => {
            w.push(6);
            w.word(fields.len() as u32);
            for (k, s) in fields {
                w.blob(k.as_bytes());
                write_shape(w, s)
            }
        }
    }
}
fn shape(r: &mut Reader<'_>, depth: u32, room: &mut usize) -> Checked<Shape> {
    require(depth <= 64 && *room >= 32, "shape depth or size")?;
    *room -= 32;
    Ok(match r.byte()? {
        0 => Shape::Number,
        1 => Shape::Bool,
        2 => Shape::String,
        3 => Shape::Unit,
        4 => Shape::Option(Box::new(shape(r, depth + 1, room)?)),
        5 => Shape::List(Box::new(shape(r, depth + 1, room)?)),
        6 => {
            let mut fields = Vec::new();
            for _ in 0..r.word()? {
                let k = r.text()?;
                require(k.len() <= *room, "field name length")?;
                *room -= k.len();
                fields.push((k, shape(r, depth + 1, room)?))
            }
            Shape::Record(fields)
        }
        _ => return Err(invalid("shape tag")),
    })
}
pub(crate) fn encode(s: &Snapshot) -> EncodedSnapshot {
    let s = &s.state;
    let mut w = b"EXSN".to_vec();
    w.word(1);
    w.word(1);
    let code = s.program.as_ref().map_or(&[][..], |p| p.0.wire.as_slice());
    w.extend(Sha256::digest(code));
    w.blob(code);
    w.long(s.inputs.clock_ms as u64);
    w.extend(s.inputs.random_seed);
    w.blob(s.inputs.locale.as_bytes());
    w.blob(s.inputs.time_zone.as_bytes());
    w.extend(s.random);
    w.long(s.limits.call_fuel);
    w.long(s.limits.task_fuel);
    for n in [s.threshold, s.fuel, s.next_request, s.next_call] {
        w.long(n)
    }
    s.heap.encode(&mut w);
    for table in [&s.globals, &s.shared] {
        w.word(table.len() as u32);
        for v in table {
            w.long(v.bits())
        }
    }
    w.word(s.pending.len() as u32);
    for (id, v) in &s.pending {
        w.long(id.0);
        w.long(v.bits())
    }
    w.word(s.calls.len() as u32);
    for (id, (v, sh)) in &s.calls {
        w.long(id.0);
        w.long(v.bits());
        write_shape(&mut w, sh)
    }
    w.word(s.weak.len() as u32);
    for row in &s.weak {
        w.push(row.kind as u8);
        for v in [row.owner, row.key, row.value] {
            w.long(v.bits())
        }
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
fn records(s: &mut State) -> Checked<()> {
    let h = &s.heap;
    for (id, e) in h.entries.iter().enumerate() {
        let Some(e) = e else { continue };
        let v = V::handle(e.kind, id as u32);
        let b = h.bytes(v).unwrap();
        if e.kind == K::String {
            let count = string::Index::measure(b)?;
            require(
                s.charge().saturating_add(64 + 4 * count) <= s.limits.heap_bytes,
                "string index cap",
            )?;
            let idx = string::Index::build(b, count)?;
            s.index_bytes += 64 + idx.offsets.len() * 4;
            s.strings.insert(id as u32, idx);
            continue;
        }
        if e.kind == K::ArrayBuffer {
            continue;
        }
        require(b.len().is_multiple_of(8), "partial value word")?;
        let words = || h.words(v).unwrap();
        for word in words() {
            h.valid(word)?
        }
        let n = b.len() / 8;
        let has = |w: V, k| w.reference().is_some_and(|(t, _)| t == k);
        let valid = match e.kind {
            K::Array => true,
            K::Object => {
                let mut names = BTreeSet::new();
                let mut symbols = BTreeSet::new();
                n.is_multiple_of(2)
                    && words().step_by(2).all(|w| {
                        (has(w, K::String) && names.insert(h.bytes(w).unwrap()))
                            || (has(w, K::Symbol) && symbols.insert(w.bits()))
                    })
            }
            K::Class => {
                n == 3
                    && words()
                        .next()
                        .is_some_and(|v| v == V::UNDEFINED || has(v, K::Closure))
                    && words()
                        .nth(1)
                        .is_some_and(|v| v == V::NULL || has(v, K::Class))
                    && has(words().nth(2).unwrap(), K::Instance)
            }
            K::Instance => {
                n == 2
                    && has(words().next().unwrap(), K::Object)
                    && words()
                        .nth(1)
                        .is_some_and(|v| v == V::NULL || has(v, K::Instance))
            }
            K::Getter => n == 1 && has(words().next().unwrap(), K::Closure),
            K::Symbol => n == 1 && has(words().next().unwrap(), K::String),
            K::Cell => n == 1,
            K::TypedArray => n == 1 && has(words().next().unwrap(), K::ArrayBuffer),
            K::Closure => {
                let f = words().next().and_then(V::as_number);
                f.filter(|&i| i >= 0. && i.fract() == 0.)
                    .and_then(|i| s.program.as_ref()?.0.functions.get(i as usize))
                    .is_some_and(|f| n == 1 + f.captures as usize)
            }
            K::WeakMap | K::WeakSet | K::WeakRef => n == 0,
            K::FinalizationRegistry => n == 1 && has(words().next().unwrap(), K::Closure),
            K::Promise => {
                let status = words().next().and_then(V::as_number);
                n >= 2
                    && n.is_multiple_of(2)
                    && match status {
                        Some(0. | 3.) => {
                            (if status == Some(0.) {
                                words().nth(1) == Some(V::UNDEFINED)
                            } else {
                                has(words().nth(1).unwrap(), K::Promise)
                            }) && words().skip(2).enumerate().all(|(i, w)| {
                                if i % 2 == 0 {
                                    w == V::UNDEFINED || has(w, K::Closure)
                                } else {
                                    has(w, K::Promise)
                                }
                            })
                        }
                        Some(1. | 2.) => n == 2,
                        _ => false,
                    }
            }
            _ => false,
        };
        require(valid, "invalid record layout")?
    }
    Ok(())
}
pub(crate) fn restore(
    encoded: &EncodedSnapshot,
    mut limits: Limits,
    inputs: Option<SessionInputs>,
    generations: Rc<Cell<u64>>,
) -> Checked<Realm> {
    require(
        <[u8; 32]>::from(Sha256::digest(&encoded.bytes)) == encoded.digest,
        "snapshot digest",
    )?;
    let mut r = Reader(&encoded.bytes);
    require(
        r.take(4)? == b"EXSN" && r.word()? == 1 && r.word()? == 1,
        "snapshot format or page ABI",
    )?;
    let digest = r.array::<32>()?;
    let code = r.blob()?;
    require(
        digest == <[u8; 32]>::from(Sha256::digest(code)),
        "embedded bytecode digest",
    )?;
    let program = if code.is_empty() {
        None
    } else {
        Some(verify_bytecode(code)?)
    };
    let recorded = SessionInputs {
        clock_ms: r.long()? as i64,
        random_seed: r.array()?,
        locale: r.text()?,
        time_zone: r.text()?,
    };
    let random = r.array()?;
    let (call, task) = (r.long()?, r.long()?);
    if inputs.is_none() {
        require(
            call <= limits.call_fuel && task <= limits.task_fuel,
            "recorded turn fuel exceeds the supplied limits",
        )?;
        limits.call_fuel = call;
        limits.task_fuel = task;
    }
    let threshold = r.long()?;
    let fuel = r.long()?;
    let next_request = r.long()?;
    let next_call = r.long()?;
    require(
        threshold >= 256 << 10
            && threshold.is_power_of_two()
            && next_request != 0
            && next_call != 0,
        "collector or identity counters",
    )?;
    let heap = Heap::decode(&mut r, limits)?;
    let mut s = State {
        limits,
        inputs: recorded,
        random,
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
    };
    records(&mut s)?;
    let room = |s: &State| {
        limits
            .heap_bytes
            .checked_sub(s.charge())
            .ok_or_else(|| invalid("checkpoint exceeds heap cap"))
    };
    let n = r.word()? as usize;
    require(
        n == s.program.as_ref().map_or(0, |p| p.0.globals as usize) && n <= room(&s)? / 8,
        "global table length",
    )?;
    for _ in 0..n {
        s.globals.push(value(&mut r, &s.heap, None)?)
    }
    let n = r.word()? as usize;
    require(n <= room(&s)? / 8, "buffer table length")?;
    let mut identities = BTreeSet::new();
    for _ in 0..n {
        let buf = value(&mut r, &s.heap, Some(K::ArrayBuffer))?;
        require(identities.insert(buf.bits()), "duplicate shared buffer")?;
        s.shared.push(buf)
    }
    let mut prev = 0;
    for _ in 0..r.word()? {
        require(room(&s)? >= 64, "request table cap")?;
        let id = r.long()?;
        require(id > prev && id < next_request, "request id")?;
        prev = id;
        let p = value(&mut r, &s.heap, Some(K::Promise))?;
        require(identities.insert(p.bits()), "duplicate request promise")?;
        s.pending.insert(RequestId(id), p);
    }
    prev = 0;
    for _ in 0..r.word()? {
        let available = room(&s)?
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
    require(n <= room(&s)? / 32, "weak table length")?;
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
        let key = value(&mut r, &s.heap, None)?;
        let val = value(&mut r, &s.heap, None)?;
        require(
            if kind == WeakKind::Cleanup {
                key.as_number().is_some_and(|v| {
                    batches.insert(v as usize);
                    v >= 1. && v <= n as f64 && v.fract() == 0. && key == V::number(v)
                })
            } else {
                key.reference().is_some_and(|(k, _)| k != K::String)
            },
            "weak key",
        )?;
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
            kind,
            owner,
            key,
            value: val,
        })
    }
    require(
        batches.into_iter().enumerate().all(|(i, b)| b == i + 1),
        "cleanup batch order",
    )?;
    r.end()?;
    if let Some(i) = inputs {
        s.random = i.random_seed;
        s.inputs = i
    }
    room(&s)?;
    Realm::open(s, generations)
}
