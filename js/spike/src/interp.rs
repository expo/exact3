//! The dispatch loop: one `match` over fixed-width instructions, registers
//! in a window of the register file, fuel charged by the rule the build
//! selects (one unit an instruction, or a block's length at its entry).

use crate::asm::{Func, Kind, Op, Program};
use crate::realm::*;
use crate::value::{to_int32, Value};

/// The frame's registers. By default a fixed 256-entry window, so a `u8`
/// register index needs no bounds check; `checked-regs` uses a slice of the
/// function's own size, checked at every access.
#[cfg(not(feature = "checked-regs"))]
#[inline(always)]
fn win(regs: &mut [Value], base: usize, _n: u8) -> &mut [Value; WINDOW] {
    (&mut regs[base..base + WINDOW]).try_into().unwrap()
}
#[cfg(feature = "checked-regs")]
#[inline(always)]
fn win(regs: &mut [Value], base: usize, n: u8) -> &mut [Value] {
    &mut regs[base..base + n as usize]
}

/// A trusted handle field (the record's layout says it holds a handle).
#[inline(always)]
fn hd(v: Value) -> usize {
    v.as_raw() as u32 as usize
}

#[inline(always)]
fn iter_result(words: &mut Vec<Value>, at: usize, v: Value, done: bool) {
    place(words, at, &[hdr(K_OBJ, 2, 4, S_ITER_RESULT as u32), Value::UNDEFINED, v, Value::bool(done)]);
}

/// Writes a new record's words at `at`: the arena's end (bump) or a free
/// slot (mark-sweep).
#[inline(always)]
fn place(words: &mut Vec<Value>, at: usize, src: &[Value]) {
    if at == words.len() {
        words.extend_from_slice(src);
    } else {
        words[at..at + src.len()].copy_from_slice(src);
    }
}

#[inline(always)]
fn fill(words: &mut Vec<Value>, at: usize, n: usize, v: Value) {
    if at == words.len() {
        words.resize(at + n, v);
    } else {
        words[at..at + n].fill(v);
    }
}

#[inline(never)]
fn num2(stats: &mut Stats, x: Value, y: Value) -> Option<(f64, f64)> {
    stats.num_slow += 1;
    Some((x.to_number()?, y.to_number()?))
}

/// The cache-miss path of a named read: the property's holder, slot and
/// flags, with the site's cache filled when the holder is the receiver or
/// its prototype.
#[inline(never)]
pub(crate) fn get_miss(words: &[Value], shapes: &[Shape], cache: &mut Cache, stats: &mut Stats, oh: usize, atom: u32) -> Option<(usize, usize, u8)> {
    stats.get_slow += 1;
    let found = lookup(words, shapes, oh, atom)?;
    let (holder, slot, flags) = found;
    let sh = h_shape(words[oh].as_raw());
    let cap = h_cap(words[holder].as_raw());
    if slot < cap {
        let off = (SLOT0 + slot) as u32;
        let getter = if flags & ACCESSOR != 0 { 2 } else { 0 };
        let e = if holder == oh {
            Some(Entry { shape: sh, kind: getter, off, holder: Value::UNDEFINED, hshape: 0 })
        } else if shapes[sh as usize].proto.as_obj() == Some(holder as u32) {
            Some(Entry { shape: sh, kind: getter + 1, off, holder: Value::obj(holder as u32), hshape: h_shape(words[holder].as_raw()) })
        } else {
            None
        };
        if let Some(e) = e {
            let i = cache.next as usize % WAYS;
            cache.e[i] = e;
            cache.next = cache.next.wrapping_add(1);
        }
    }
    Some(found)
}

impl Vm {
    pub fn run(&mut self, host: &mut dyn Host) -> Outcome {
        let Vm { prog, h, shapes, roots, lit_shapes, regs, frames, fuel_left, fuel_given, caches, stats } = self;
        let prog: &Program = prog;
        let top = *frames.last().unwrap();
        let mut func: &Func = &prog.funcs[top.fid as usize];
        let mut code: &[Op] = &func.code;
        let mut pc = top.pc as usize;
        let mut base = top.base as usize;
        let mut fuel = *fuel_left;
        if regs.len() < base + 2 * WINDOW {
            regs.resize(base + 2 * WINDOW, Value::UNDEFINED);
        }
        let mut w = win(regs, base, func.nregs);

        macro_rules! r {
            ($i:expr) => {
                w[$i as usize]
            };
        }
        macro_rules! fail {
            ($e:expr) => {{
                frames.last_mut().unwrap().pc = pc as u32;
                *fuel_left = fuel;
                return Outcome::Error($e);
            }};
        }
        // Block fuel: charge the block at `t` or stop before it.
        macro_rules! charge {
            ($t:expr) => {{
                #[cfg(feature = "block-fuel")]
                {
                    let c = func.cost[$t] as i64;
                    if fuel < c {
                        pc = $t;
                        frames.last_mut().unwrap().pc = pc as u32;
                        *fuel_left = fuel;
                        return Outcome::Fuel;
                    }
                    fuel -= c;
                }
            }};
        }
        // Edge fuel: one unit for a call or a backward jump, paid before the
        // instruction runs; a run stops before the one it cannot pay for.
        macro_rules! edge {
            ($cond:expr) => {{
                #[cfg(feature = "edge-fuel")]
                {
                    if $cond {
                        if fuel < 1 {
                            pc -= 1;
                            frames.last_mut().unwrap().pc = pc as u32;
                            *fuel_left = fuel;
                            return Outcome::Fuel;
                        }
                        fuel -= 1;
                    }
                }
            }};
        }
        macro_rules! goto {
            ($t:expr) => {{
                let t = $t as usize;
                charge!(t);
                pc = t;
            }};
        }
        macro_rules! fall {
            () => {{
                charge!(pc);
            }};
        }
        #[cfg(feature = "mark-sweep")]
        macro_rules! alloc {
            ($n:expr) => {{
                let n: usize = $n;
                match ms_alloc(h, n, true) {
                    Some(at) => at,
                    None => {
                        frames.last_mut().unwrap().pc = pc as u32;
                        if let Err(e) = crate::sweep::collect(h, shapes, roots, regs, frames, caches, stats, prog, n) {
                            fail!(e)
                        }
                        w = win(regs, base, func.nregs);
                        match ms_alloc(h, n, false) {
                            Some(at) => at,
                            None => fail!(Error::Heap),
                        }
                    }
                }
            }};
        }
        #[cfg(not(feature = "mark-sweep"))]
        macro_rules! alloc {
            ($n:expr) => {{
                let n: usize = $n;
                if h.words.len() + n > h.next_gc {
                    frames.last_mut().unwrap().pc = pc as u32;
                    if let Err(e) = collect(h, shapes, roots, regs, frames, caches, stats, prog, n) {
                        fail!(e)
                    }
                    w = win(regs, base, func.nregs);
                }
                h.words.len()
            }};
        }
        // Enter closure `cv` (function `nfid`) with its window at `nb`.
        macro_rules! invoke {
            ($cv:expr, $nfid:expr, $nb:expr, $ret:expr, $kind:expr, $argc:expr) => {{
                if frames.len() >= MAX_FRAMES {
                    fail!(Error::Range("call stack"))
                }
                frames.last_mut().unwrap().pc = pc as u32;
                let nb: usize = $nb;
                if regs.len() < nb + WINDOW {
                    regs.resize(nb + 2 * WINDOW, Value::UNDEFINED);
                }
                let nfid: usize = $nfid;
                frames.push(Frame { fid: nfid as u32, pc: 0, base: nb as u32, ret: $ret, kind: $kind, clo: $cv, gen: Value::UNDEFINED });
                func = &prog.funcs[nfid];
                code = &func.code;
                base = nb;
                pc = 0;
                w = win(regs, base, func.nregs);
                let lo = 1 + ($argc as usize).min(func.nparams as usize);
                w[lo..func.nregs as usize].fill(Value::UNDEFINED);
                charge!(0);
            }};
        }
        // Return `v` to the frame below the one just popped (`fr`).
        macro_rules! back {
            ($fr:expr, $v:expr) => {{
                let top = *frames.last().unwrap();
                func = &prog.funcs[top.fid as usize];
                code = &func.code;
                pc = top.pc as usize;
                base = top.base as usize;
                w = win(regs, base, func.nregs);
                w[$fr.ret as usize] = $v;
            }};
        }

        // A named read through the site's cache (and a getter call).
        macro_rules! get_prop {
            ($d:expr, $o:expr, $site:expr) => {{
                let (d, o, site) = ($d, $o, $site);
                    let ov = r!(o);
                        let Some(oh) = ov.as_obj() else { fail!(Error::Type("property of a primitive")) };
                        let oh = oh as usize;
                        let sh = h_shape(h.words[oh].as_raw());
                        let c = &caches[site as usize];
                        let mut hit = None;
                        for e in &c.e {
                            if e.shape == sh {
                                hit = Some(*e);
                                break;
                            }
                        }
                        let getter;
                        match hit {
                            Some(e) if e.kind == 0 => {
                                r!(d) = h.words[oh + e.off as usize];
                                continue;
                            }
                            Some(e) if e.kind & 1 == 1 && h_shape(h.words[hd(e.holder)].as_raw()) == e.hshape => {
                                let v = h.words[hd(e.holder) + e.off as usize];
                                if e.kind == 1 {
                                    r!(d) = v;
                                    continue;
                                }
                                getter = v;
                            }
                            Some(e) if e.kind == 2 => getter = h.words[oh + e.off as usize],
                            _ => {
                                let atom = prog.sites[site as usize];
                                match get_miss(&h.words, shapes, &mut caches[site as usize], stats, oh, atom) {
                                    None => {
                                        r!(d) = Value::UNDEFINED;
                                        continue;
                                    }
                                    Some((holder, slot, flags)) => {
                                        let v = read_slot(&h.words, holder, slot);
                                        if flags & ACCESSOR == 0 {
                                            r!(d) = v;
                                            continue;
                                        }
                                        getter = v;
                                    }
                                }
                            }
                        }
                        // A getter: call it with the receiver as `this`.
                        let Some(gh) = getter.as_obj() else { fail!(Error::Type("getter is not a function")) };
                        if h_kind(h.words[gh as usize].as_raw()) != K_CLOSURE {
                            fail!(Error::Unsupported("native getter"))
                        }
                        let nfid = h.words[gh as usize + CL_FUNC].as_raw() as usize;
                        let nb = base + func.nregs as usize;
                        regs_this(regs, nb, ov);
                        invoke!(getter, nfid, nb, d, FrameKind::Normal, 0);
            }};
        }
        // The call half of a fused pair: when the next instruction is the
        // pair's call and `cv` an ordinary closure, make the call and skip
        // it; otherwise fall through to it.
        macro_rules! fused_call {
            ($cv:expr) => {{
                let cv: Value = $cv;
                let next = code[pc];
                if let Op::Call { d: cd, s, argc, .. } | Op::CallM { d: cd, s, argc, .. } = next {
                    if let Some(ch) = cv.as_obj() {
                        let ch = ch as usize;
                        let paid = cfg!(feature = "block-fuel") || fuel >= 1;
                        if paid && !cfg!(feature = "copy-args") && h_kind(h.words[ch].as_raw()) == K_CLOSURE {
                            let nfid = h.words[ch + CL_FUNC].as_raw() as usize;
                            if prog.funcs[nfid].kind == Kind::Normal {
                                #[cfg(not(feature = "block-fuel"))]
                                {
                                    fuel -= 1;
                                }
                                pc += 1;
                                if let Op::Call { .. } = next {
                                    r!(s) = Value::UNDEFINED;
                                }
                                invoke!(cv, nfid, base + s as usize, cd, FrameKind::Normal, argc);
                            }
                        }
                    }
                }
            }};
        }

        #[cfg(feature = "block-fuel")]
        charge!(pc);

        loop {
            let op = code[pc];
            #[cfg(not(any(feature = "block-fuel", feature = "edge-fuel")))]
            {
                if fuel <= 0 {
                    frames.last_mut().unwrap().pc = pc as u32;
                    *fuel_left = fuel;
                    return Outcome::Fuel;
                }
                fuel -= 1;
            }
            pc += 1;
            match op {
                Op::Mov { d, s } => r!(d) = r!(s),
                Op::LoadI { d, i } => r!(d) = Value::num(i as f64),
                Op::LoadK { d, k } => r!(d) = Value::num(func.consts[k as usize]),
                Op::LoadUndef { d } => r!(d) = Value::UNDEFINED,
                Op::LoadNull { d } => r!(d) = Value::NULL,
                Op::GetEnv { d } => {
                    let clo = frames.last().unwrap().clo;
                    r!(d) = h.words[hd(clo) + CL_ENV];
                }
                Op::LoadEnv { d, e, i } => r!(d) = h.words[hd(r!(e)) + ENV_SLOT0 + i as usize],
                Op::LoadEnvF { d, e, i } => {
                    let cv = h.words[hd(r!(e)) + ENV_SLOT0 + i as usize];
                    r!(d) = cv;
                    fused_call!(cv);
                }
                Op::StoreEnv { e, i, s } => h.words[hd(r!(e)) + ENV_SLOT0 + i as usize] = r!(s),
                Op::NewEnv { d, p, n } => {
                    let at = alloc!(ENV_SLOT0 + n as usize);
                    place(&mut h.words, at, &[hdr(K_ENV, 0, ENV_SLOT0 + n as usize, 0), r!(p)]);
                    fill(&mut h.words, at + ENV_SLOT0, n as usize, Value::UNDEFINED);
                    r!(d) = Value::obj(at as u32);
                }
                Op::Add { d, a, b } => {
                    let (x, y) = (r!(a), r!(b));
                    if x.is_num() && y.is_num() {
                        r!(d) = Value::num(x.num_unchecked() + y.num_unchecked());
                    } else {
                        let Some((x, y)) = num2(stats, x, y) else { fail!(Error::Unsupported("+ on an object")) };
                        r!(d) = Value::num(x + y);
                    }
                }
                Op::Sub { d, a, b } => {
                    let (x, y) = (r!(a), r!(b));
                    if x.is_num() && y.is_num() {
                        r!(d) = Value::num(x.num_unchecked() - y.num_unchecked());
                    } else {
                        let Some((x, y)) = num2(stats, x, y) else { fail!(Error::Unsupported("- on an object")) };
                        r!(d) = Value::num(x - y);
                    }
                }
                Op::Mul { d, a, b } => {
                    let (x, y) = (r!(a), r!(b));
                    if x.is_num() && y.is_num() {
                        r!(d) = Value::num(x.num_unchecked() * y.num_unchecked());
                    } else {
                        let Some((x, y)) = num2(stats, x, y) else { fail!(Error::Unsupported("* on an object")) };
                        r!(d) = Value::num(x * y);
                    }
                }
                Op::AddI { d, a, i } => {
                    let x = r!(a);
                    if x.is_num() {
                        r!(d) = Value::num(x.num_unchecked() + i as f64);
                    } else {
                        let Some((x, _)) = num2(stats, x, Value::num(0.)) else { fail!(Error::Unsupported("+ on an object")) };
                        r!(d) = Value::num(x + i as f64);
                    }
                }
                Op::Inc { d, s } => {
                    let x = r!(s);
                    if x.is_num() {
                        r!(d) = Value::num(x.num_unchecked() + 1.);
                    } else {
                        let Some((x, _)) = num2(stats, x, Value::num(0.)) else { fail!(Error::Unsupported("++ on an object")) };
                        r!(d) = Value::num(x + 1.);
                    }
                }
                Op::BitAnd { d, a, b } => {
                    let (x, y) = (r!(a), r!(b));
                    let Some((x, y)) = (if x.is_num() && y.is_num() { Some((x.num_unchecked(), y.num_unchecked())) } else { num2(stats, x, y) }) else {
                        fail!(Error::Unsupported("& on an object"))
                    };
                    r!(d) = Value::num((to_int32(x) & to_int32(y)) as f64);
                }
                Op::BitAndI { d, a, i } => {
                    let x = r!(a);
                    let Some((x, _)) = (if x.is_num() { Some((x.num_unchecked(), 0.)) } else { num2(stats, x, Value::num(0.)) }) else {
                        fail!(Error::Unsupported("& on an object"))
                    };
                    r!(d) = Value::num((to_int32(x) & i as i32) as f64);
                }
                Op::Lt { d, a, b } => {
                    let (x, y) = (r!(a), r!(b));
                    let Some((x, y)) = (if x.is_num() && y.is_num() { Some((x.num_unchecked(), y.num_unchecked())) } else { num2(stats, x, y) }) else {
                        fail!(Error::Unsupported("< on an object"))
                    };
                    r!(d) = Value::bool(x < y);
                }
                Op::Jmp { t } => {
                    edge!((t as usize) < pc);
                    goto!(t)
                }
                Op::JTrue { c, t } => {
                    edge!((t as usize) < pc);
                    if r!(c).truthy() {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::JFalse { c, t } => {
                    edge!((t as usize) < pc);
                    if !r!(c).truthy() {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::JLt { a, b, t } | Op::JNLt { a, b, t } | Op::JGe { a, b, t } => {
                    edge!((t as usize) < pc);
                    let (x, y) = (r!(a), r!(b));
                    let Some((x, y)) = (if x.is_num() && y.is_num() { Some((x.num_unchecked(), y.num_unchecked())) } else { num2(stats, x, y) }) else {
                        fail!(Error::Unsupported("comparison of an object"))
                    };
                    let jump = match op {
                        Op::JLt { .. } => x < y,
                        Op::JNLt { .. } => !(x < y),
                        _ => x >= y,
                    };
                    if jump {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::JStrictEq { a, b, t } => {
                    edge!((t as usize) < pc);
                    if r!(a).strict_eq(r!(b)) {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::JStrictNe { a, b, t } => {
                    edge!((t as usize) < pc);
                    if !r!(a).strict_eq(r!(b)) {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::IncJLt { a, b, t } => {
                    edge!((t as usize) < pc);
                    #[cfg(not(any(feature = "block-fuel", feature = "edge-fuel")))]
                    {
                        // The pair costs two: stop before it if the second
                        // unit is not there.
                        if fuel < 1 {
                            fuel += 1;
                            pc -= 1;
                            frames.last_mut().unwrap().pc = pc as u32;
                            *fuel_left = fuel;
                            return Outcome::Fuel;
                        }
                        fuel -= 1;
                    }
                    let (x, y) = (r!(a), r!(b));
                    let (x, y) = if x.is_num() && y.is_num() {
                        (x.num_unchecked() + 1., y.num_unchecked())
                    } else {
                        let Some((x, y)) = num2(stats, x, y) else { fail!(Error::Unsupported("comparison of an object")) };
                        (x + 1., y)
                    };
                    r!(a) = Value::num(x);
                    if x < y {
                        goto!(t)
                    } else {
                        fall!()
                    }
                }
                Op::GetProp { d, o, site } => get_prop!(d, o, site),
                Op::GetPropF { d, o, site } => {
                    // The fast path: a cached data property holding an
                    // ordinary closure, called by the `CallM` that follows.
                    let ov = r!(o);
                    let mut callee = None;
                    if let Some(oh) = ov.as_obj() {
                        let oh = oh as usize;
                        let sh = h_shape(h.words[oh].as_raw());
                        for e in &caches[site as usize].e {
                            if e.shape == sh {
                                if e.kind == 0 {
                                    callee = Some(h.words[oh + e.off as usize]);
                                } else if e.kind == 1 && h_shape(h.words[hd(e.holder)].as_raw()) == e.hshape {
                                    callee = Some(h.words[hd(e.holder) + e.off as usize]);
                                }
                                break;
                            }
                        }
                    }
                    match callee {
                        Some(cv) => {
                            r!(d) = cv;
                            fused_call!(cv);
                        }
                        None => get_prop!(d, o, site),
                    }
                }
                Op::SetProp { o, s, site } => {
                    let ov = r!(o);
                    let Some(oh) = ov.as_obj() else { fail!(Error::Type("property of a primitive")) };
                    let oh = oh as usize;
                    let sh = h_shape(h.words[oh].as_raw());
                    let c = &caches[site as usize];
                    let mut off = 0;
                    for e in &c.e {
                        if e.shape == sh && e.kind == 0 {
                            off = e.off as usize;
                            break;
                        }
                    }
                    if off != 0 {
                        h.words[oh + off] = r!(s);
                        continue;
                    }
                    stats.set_slow += 1;
                    let atom = prog.sites[site as usize];
                    match lookup(&h.words, shapes, oh, atom) {
                        Some((holder, slot, 0)) if holder == oh => {
                            let cap = h_cap(h.words[oh].as_raw());
                            if slot < cap {
                                let c = &mut caches[site as usize];
                                let i = c.next as usize % WAYS;
                                c.e[i] = Entry { shape: sh, kind: 0, off: (SLOT0 + slot) as u32, holder: Value::UNDEFINED, hshape: 0 };
                                c.next = c.next.wrapping_add(1);
                                h.words[oh + SLOT0 + slot] = r!(s);
                            } else {
                                let ovf = hd(h.words[oh + OVF]);
                                h.words[ovf + 1 + slot - cap] = r!(s);
                            }
                        }
                        Some((_, _, f)) if f & ACCESSOR != 0 => fail!(Error::Type("assignment to a property without a setter")),
                        _ => {
                            // A new own property: a transition, inside the
                            // record's inline capacity.
                            let ns = transition(shapes, sh, atom, 0);
                            let slot = shapes[ns as usize].keys.len() - 1;
                            let w0 = h.words[oh].as_raw();
                            if slot >= h_cap(w0) {
                                fail!(Error::Unsupported("overflow growth at run time"))
                            }
                            h.words[oh] = Value::raw(w0 & !(0xff_ffffu64 << 40) | (ns as u64) << 40);
                            h.words[oh + SLOT0 + slot] = r!(s);
                        }
                    }
                }
                Op::GetIdx { d, o, i } | Op::GetIdxI { d, o, i } => {
                    let ov = r!(o);
                    let iv = if let Op::GetIdxI { .. } = op { Value::num(i as f64) } else { r!(i) };
                    if let Some(ah) = ov.as_obj() {
                        let ah = ah as usize;
                        if h_kind(h.words[ah].as_raw()) == K_ARR && iv.is_num() {
                            let x = iv.num_unchecked();
                            let k = x as u32;
                            if k as f64 == x && k < h.words[ah + ARR_LEN].num_unchecked() as u32 {
                                let v = h.words[hd(h.words[ah + ARR_ELEMS]) + 1 + k as usize];
                                if v != hole() {
                                    r!(d) = v;
                                    continue;
                                }
                            }
                            // Out of bounds, or a hole: no prototype in the
                            // spike holds an element.
                            if k as f64 == x {
                                stats.idx_slow += 1;
                                r!(d) = Value::UNDEFINED;
                                continue;
                            }
                        }
                        fail!(Error::Unsupported("keyed access by a non-index"))
                    }
                    fail!(Error::Type("element of a primitive"))
                }
                Op::SetIdx { o, i, s } => {
                    let (ov, iv) = (r!(o), r!(i));
                    let Some(ah) = ov.as_obj() else { fail!(Error::Type("element of a primitive")) };
                    let ah = ah as usize;
                    if h_kind(h.words[ah].as_raw()) != K_ARR || !iv.is_num() {
                        fail!(Error::Unsupported("keyed store by a non-index"))
                    }
                    let x = iv.num_unchecked();
                    let k = x as u32;
                    if k as f64 != x {
                        fail!(Error::Unsupported("keyed store by a non-index"))
                    }
                    let len = h.words[ah + ARR_LEN].num_unchecked() as u32;
                    let eh = hd(h.words[ah + ARR_ELEMS]);
                    if k < len {
                        h.words[eh + 1 + k as usize] = r!(s);
                        continue;
                    }
                    stats.idx_slow += 1;
                    let cap = h_size(h.words[eh].as_raw()) - 1;
                    if (k as usize) < cap {
                        for j in len as usize..k as usize {
                            h.words[eh + 1 + j] = hole();
                        }
                        h.words[eh + 1 + k as usize] = r!(s);
                        h.words[ah + ARR_LEN] = Value::num(k as f64 + 1.);
                        continue;
                    }
                    if k > 1 << 20 {
                        fail!(Error::Unsupported("sparse array"))
                    }
                    let ncap = (k as usize + 1).max(cap * 2).max(4);
                    let at = alloc!(1 + ncap);
                    let ah = hd(r!(o));
                    let eh = hd(h.words[ah + ARR_ELEMS]);
                    place(&mut h.words, at, &[hdr(K_ELEMS, 0, 1 + ncap, 0)]);
                    if at + 1 == h.words.len() {
                        h.words.extend_from_within(eh + 1..eh + 1 + len as usize);
                    } else {
                        h.words.copy_within(eh + 1..eh + 1 + len as usize, at + 1);
                    }
                    fill(&mut h.words, at + 1 + len as usize, ncap - len as usize, hole());
                    h.words[at + 1 + k as usize] = r!(s);
                    h.words[ah + ARR_ELEMS] = Value::obj(at as u32);
                    h.words[ah + ARR_LEN] = Value::num(k as f64 + 1.);
                }
                Op::NewObj { d, lit, first } => {
                    let s = lit_shapes[lit as usize];
                    let n = shapes[s as usize].cap as usize;
                    let at = alloc!(SLOT0 + n);
                    place(&mut h.words, at, &[hdr(K_OBJ, n, SLOT0 + n, s), Value::UNDEFINED]);
                    place(&mut h.words, at + SLOT0, &w[first as usize..first as usize + n]);
                    r!(d) = Value::obj(at as u32);
                }
                Op::NewArr { d, first, n } => {
                    let n = n as usize;
                    #[cfg(not(feature = "mark-sweep"))]
                    {
                        // One allocation holds both records.
                        let at = alloc!(4 + 1 + n);
                        place(&mut h.words, at, &[
                            hdr(K_ARR, 0, 4, S_ARRAY as u32),
                            Value::UNDEFINED,
                            Value::num(n as f64),
                            Value::obj(at as u32 + 4),
                            hdr(K_ELEMS, 0, 1 + n, 0),
                        ]);
                        place(&mut h.words, at + 5, &w[first as usize..first as usize + n]);
                        r!(d) = Value::obj(at as u32);
                    }
                    #[cfg(feature = "mark-sweep")]
                    {
                        // Two records, each reusable by its own size; the
                        // elements are rooted in `d` while the array is made.
                        let e = alloc!(1 + n);
                        place(&mut h.words, e, &[hdr(K_ELEMS, 0, 1 + n, 0)]);
                        place(&mut h.words, e + 1, &w[first as usize..first as usize + n]);
                        r!(d) = Value::obj(e as u32);
                        let at = alloc!(4);
                        let ev = r!(d);
                        place(&mut h.words, at, &[hdr(K_ARR, 0, 4, S_ARRAY as u32), Value::UNDEFINED, Value::num(n as f64), ev]);
                        r!(d) = Value::obj(at as u32);
                    }
                }
                Op::Closure { d, f, e } => {
                    let at = alloc!(CL_SIZE);
                    place(&mut h.words, at, &[
                        hdr(K_CLOSURE, 0, CL_SIZE, S_FUNCTION as u32),
                        Value::UNDEFINED,
                        Value::raw(f as u64),
                        r!(e),
                        Value::UNDEFINED,
                        Value::raw(0),
                    ]);
                    r!(d) = Value::obj(at as u32);
                }
                Op::Call { d, f, s, argc } | Op::CallM { d, f, s, argc } => {
                    edge!(true);
                    if let Op::Call { .. } = op {
                        r!(s) = Value::UNDEFINED;
                    }
                    let cv = r!(f);
                    let Some(ch) = cv.as_obj() else { fail!(Error::Type("not a function")) };
                    let ch = ch as usize;
                    let kind = h_kind(h.words[ch].as_raw());
                    if kind == K_CLOSURE {
                        let nfid = h.words[ch + CL_FUNC].as_raw() as usize;
                        match prog.funcs[nfid].kind {
                            Kind::Normal => {
                                #[cfg(not(feature = "copy-args"))]
                                let nb = base + s as usize;
                                #[cfg(feature = "copy-args")]
                                let nb = {
                                    let nb = base + func.nregs as usize;
                                    if regs.len() < nb + WINDOW {
                                        regs.resize(nb + 2 * WINDOW, Value::UNDEFINED);
                                    }
                                    regs.copy_within(base + s as usize..base + s as usize + 1 + argc as usize, nb);
                                    nb
                                };
                                invoke!(cv, nfid, nb, d, FrameKind::Normal, argc)
                            }
                            Kind::Ctor => fail!(Error::Type("a class constructor called without new")),
                            Kind::Generator => {
                                stats.call_slow += 1;
                                let gf = &prog.funcs[nfid];
                                let n = gf.nregs as usize;
                                let at = alloc!(G_REGS + n);
                                let cv = r!(f);
                                place(&mut h.words, at, &[
                                    hdr(K_GEN, 0, G_REGS + n, S_GEN as u32),
                                    Value::UNDEFINED,
                                    Value::num(GEN_START),
                                    Value::raw(nfid as u64),
                                    cv,
                                    Value::raw(0),
                                    Value::raw(0),
                                    Value::UNDEFINED,
                                ]);
                                for p in 0..n - 1 {
                                    let v = if p < (argc as usize).min(gf.nparams as usize) { r!(s as usize + 1 + p) } else { Value::UNDEFINED };
                                    place(&mut h.words, at + G_REGS + 1 + p, &[v]);
                                }
                                r!(d) = Value::obj(at as u32);
                            }
                        }
                    } else if kind == K_NATIVE {
                        let id = h.words[ch + NAT_ID].as_raw() as u32;
                        let arg = |w: &[Value], j: usize| if j < argc as usize { w[s as usize + 1 + j] } else { Value::UNDEFINED };
                        match Native::from(id) {
                            Some(Native::MathAbs) => {
                                let Some(x) = arg(&w[..], 0).to_number() else { fail!(Error::Unsupported("Math.abs of an object")) };
                                r!(d) = Value::num(x.abs());
                            }
                            Some(Native::ArrayValues) => {
                                if r!(s).as_obj().map(|a| h_kind(h.words[a as usize].as_raw())) != Some(K_ARR) {
                                    fail!(Error::Unsupported("values of a non-array"))
                                }
                                let at = alloc!(4);
                                place(&mut h.words, at, &[hdr(K_ARRITER, 0, 4, S_ARRITER as u32), Value::UNDEFINED, r!(s), Value::num(0.)]);
                                r!(d) = Value::obj(at as u32);
                            }
                            Some(Native::ArrayIterNext) => {
                                if r!(s).as_obj().map(|a| h_kind(h.words[a as usize].as_raw())) != Some(K_ARRITER) {
                                    fail!(Error::Type("next of a non-iterator"))
                                }
                                let at = alloc!(4);
                                let ih = hd(r!(s));
                                let av = h.words[ih + AI_ARR];
                                let (v, done) = match av.as_obj() {
                                    Some(ah) => {
                                        let ah = ah as usize;
                                        let k = h.words[ih + AI_IDX].num_unchecked() as usize;
                                        if k < h.words[ah + ARR_LEN].num_unchecked() as usize {
                                            h.words[ih + AI_IDX] = Value::num(k as f64 + 1.);
                                            let v = h.words[hd(h.words[ah + ARR_ELEMS]) + 1 + k];
                                            (if v == hole() { Value::UNDEFINED } else { v }, false)
                                        } else {
                                            h.words[ih + AI_ARR] = Value::UNDEFINED;
                                            (Value::UNDEFINED, true)
                                        }
                                    }
                                    None => (Value::UNDEFINED, true),
                                };
                                iter_result(&mut h.words, at, v, done);
                                r!(d) = Value::obj(at as u32);
                            }
                            Some(Native::GenNext) => {
                                let this = r!(s);
                                let Some(gh) = this.as_obj().filter(|g| h_kind(h.words[*g as usize].as_raw()) == K_GEN) else {
                                    fail!(Error::Type("next of a non-generator"))
                                };
                                let gh = gh as usize;
                                let state = h.words[gh + G_STATE].num_unchecked();
                                if state == GEN_DONE {
                                    let at = alloc!(4);
                                    iter_result(&mut h.words, at, Value::UNDEFINED, true);
                                    r!(d) = Value::obj(at as u32);
                                    continue;
                                }
                                if state == GEN_RUNNING {
                                    fail!(Error::Type("generator already running"))
                                }
                                if frames.len() >= MAX_FRAMES {
                                    fail!(Error::Range("call stack"))
                                }
                                let sent = arg(&w[..], 0);
                                let gfid = h.words[gh + G_FUNC].as_raw() as usize;
                                let gpc = h.words[gh + G_PC].as_raw() as u32;
                                let dst = h.words[gh + G_DST].as_raw() as usize;
                                frames.last_mut().unwrap().pc = pc as u32;
                                let nb = base + s as usize;
                                if regs.len() < nb + WINDOW {
                                    regs.resize(nb + 2 * WINDOW, Value::UNDEFINED);
                                }
                                frames.push(Frame { fid: gfid as u32, pc: gpc, base: nb as u32, ret: d, kind: FrameKind::Gen, clo: h.words[gh + G_CLO], gen: this });
                                func = &prog.funcs[gfid];
                                code = &func.code;
                                base = nb;
                                pc = gpc as usize;
                                w = win(regs, base, func.nregs);
                                let n = func.nregs as usize;
                                w[..n].copy_from_slice(&h.words[gh + G_REGS..gh + G_REGS + n]);
                                h.words[gh + G_STATE] = Value::num(GEN_RUNNING);
                                if state == GEN_SUSPENDED {
                                    w[dst] = sent;
                                } else {
                                    charge!(0);
                                }
                            }
                            None => fail!(Error::Type("unknown native")),
                        }
                    } else {
                        fail!(Error::Type("not a function"))
                    }
                }
                Op::New { d, f, s, argc } => {
                    edge!(true);
                    let cv = r!(f);
                    let ok = cv.as_obj().filter(|c| h_kind(h.words[*c as usize].as_raw()) == K_CLOSURE);
                    let Some(ch) = ok else { fail!(Error::Type("not a constructor")) };
                    let ch = ch as usize;
                    let nfid = h.words[ch + CL_FUNC].as_raw() as usize;
                    if prog.funcs[nfid].kind == Kind::Generator {
                        fail!(Error::Type("not a constructor"))
                    }
                    if h.words[ch + CL_PROTO].as_obj().is_none() {
                        fail!(Error::Unsupported("new of a function with no class prototype"))
                    }
                    let ishape = h.words[ch + CL_ISHAPE].as_raw() as u32;
                    let cap = shapes[ishape as usize].cap as usize;
                    let at = alloc!(SLOT0 + cap);
                    place(&mut h.words, at, &[hdr(K_OBJ, cap, SLOT0 + cap, ishape), Value::UNDEFINED]);
                    fill(&mut h.words, at + SLOT0, cap, Value::UNDEFINED);
                    r!(s) = Value::obj(at as u32);
                    let cv = r!(f);
                    invoke!(cv, nfid, base + s as usize, d, FrameKind::Construct, argc);
                }
                Op::Ret { s } => {
                    let kind = frames.last().unwrap().kind;
                    let v = match kind {
                        FrameKind::Entry => {
                            let v = r!(s);
                            frames.pop();
                            *fuel_left = fuel;
                            return Outcome::Done(v);
                        }
                        FrameKind::Normal => r!(s),
                        FrameKind::Construct => {
                            let v = r!(s);
                            if v.as_obj().is_some() {
                                v
                            } else {
                                w[0]
                            }
                        }
                        FrameKind::Gen => {
                            let at = alloc!(4);
                            let v = r!(s);
                            let gh = hd(frames.last().unwrap().gen);
                            h.words[gh + G_STATE] = Value::num(GEN_DONE);
                            iter_result(&mut h.words, at, v, true);
                            Value::obj(at as u32)
                        }
                    };
                    let fr = frames.pop().unwrap();
                    back!(fr, v);
                }
                Op::Yield { d, s } => {
                    let at = alloc!(4);
                    let v = r!(s);
                    let fr = *frames.last().unwrap();
                    if fr.kind != FrameKind::Gen {
                        fail!(Error::Type("yield outside a generator"))
                    }
                    let gh = hd(fr.gen);
                    let n = func.nregs as usize;
                    h.words[gh + G_REGS..gh + G_REGS + n].copy_from_slice(&w[..n]);
                    h.words[gh + G_PC] = Value::raw(pc as u64);
                    h.words[gh + G_DST] = Value::raw(d as u64);
                    h.words[gh + G_STATE] = Value::num(GEN_SUSPENDED);
                    iter_result(&mut h.words, at, v, false);
                    frames.pop();
                    back!(fr, Value::obj(at as u32));
                }
                Op::Host { d, op, s, argc } => {
                    let spent = (*fuel_given - fuel) as u64;
                    let v = host.call(op, &w[s as usize..s as usize + argc as usize], spent);
                    if v.as_obj().is_some() {
                        fail!(Error::Type("a host answered a handle"))
                    }
                    r!(d) = v;
                }
            }
        }
    }
}

/// Mark-sweep allocation: a free record of the exact size, else the arena's
/// end; `None` when a collection is due first.
#[cfg(feature = "mark-sweep")]
#[inline(always)]
fn ms_alloc(h: &mut Heap, n: usize, due: bool) -> Option<usize> {
    if due && (h.since + n > h.window || h.stress) {
        return None;
    }
    h.since += n;
    if let Some(at) = h.free.get_mut(n).and_then(|l| l.pop()) {
        return Some(at as usize);
    }
    if h.words.len() + n > h.limit {
        h.since -= n;
        return None;
    }
    Some(h.words.len())
}

/// Writes `this` at the base of a window that does not exist yet.
#[inline(always)]
fn regs_this(regs: &mut Vec<Value>, nb: usize, this: Value) {
    if regs.len() < nb + WINDOW {
        regs.resize(nb + 2 * WINDOW, Value::UNDEFINED);
    }
    regs[nb] = this;
}
