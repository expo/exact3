//! The dispatch alternative: closure-threaded code. Each instruction is
//! compiled once to a boxed closure holding its operands; the loop calls
//! them in turn. It covers the operations of the loop-only kernels, with
//! the default fuel rule (one unit an instruction, a fused pair two).

use crate::asm::Op;
use crate::interp::get_miss;
use crate::realm::*;
use crate::value::{to_int32, Value};

pub struct St<'a> {
    regs: &'a mut [Value],
    words: &'a mut Vec<Value>,
    caches: &'a mut [Cache],
    shapes: &'a [Shape],
    sites: &'a [u32],
    stats: &'a mut Stats,
    clo: Value,
    fuel: i64,
}

pub enum Ctl {
    Next,
    Jump(usize),
    Ret(Value),
    Fail,
}

type Th = Box<dyn Fn(&mut St) -> Ctl>;

fn num(v: Value) -> Option<f64> {
    v.as_num()
}

/// The closures for `code`, or `None` when an instruction is not covered.
pub fn compile(code: &[Op], consts: &[f64]) -> Option<Vec<Th>> {
    let mut out: Vec<Th> = vec![];
    for &op in code {
        let th: Th = match op {
            Op::GetEnv { d } => Box::new(move |s: &mut St| {
                s.regs[d as usize] = s.words[s.clo.as_raw() as u32 as usize + CL_ENV];
                Ctl::Next
            }),
            Op::LoadI { d, i } => Box::new(move |s: &mut St| {
                s.regs[d as usize] = Value::num(i as f64);
                Ctl::Next
            }),
            Op::LoadK { d, k } => {
                let c = consts[k as usize];
                Box::new(move |s: &mut St| {
                    s.regs[d as usize] = Value::num(c);
                    Ctl::Next
                })
            }
            Op::LoadEnv { d, e, i } => Box::new(move |s: &mut St| {
                s.regs[d as usize] = s.words[s.regs[e as usize].as_raw() as u32 as usize + ENV_SLOT0 + i as usize];
                Ctl::Next
            }),
            Op::StoreEnv { e, i, s: r } => Box::new(move |s: &mut St| {
                let at = s.regs[e as usize].as_raw() as u32 as usize + ENV_SLOT0 + i as usize;
                s.words[at] = s.regs[r as usize];
                Ctl::Next
            }),
            Op::Inc { d, s: r } => Box::new(move |s: &mut St| match num(s.regs[r as usize]) {
                Some(x) => {
                    s.regs[d as usize] = Value::num(x + 1.);
                    Ctl::Next
                }
                None => Ctl::Fail,
            }),
            Op::Add { d, a, b } => Box::new(move |s: &mut St| match (num(s.regs[a as usize]), num(s.regs[b as usize])) {
                (Some(x), Some(y)) => {
                    s.regs[d as usize] = Value::num(x + y);
                    Ctl::Next
                }
                _ => Ctl::Fail,
            }),
            Op::BitAndI { d, a, i } => Box::new(move |s: &mut St| match num(s.regs[a as usize]) {
                Some(x) => {
                    s.regs[d as usize] = Value::num((to_int32(x) & i as i32) as f64);
                    Ctl::Next
                }
                None => Ctl::Fail,
            }),
            Op::JNLt { a, b, t } => Box::new(move |s: &mut St| match (num(s.regs[a as usize]), num(s.regs[b as usize])) {
                (Some(x), Some(y)) => {
                    if !(x < y) {
                        Ctl::Jump(t as usize)
                    } else {
                        Ctl::Next
                    }
                }
                _ => Ctl::Fail,
            }),
            Op::JStrictNe { a, b, t } => Box::new(move |s: &mut St| {
                if !s.regs[a as usize].strict_eq(s.regs[b as usize]) {
                    Ctl::Jump(t as usize)
                } else {
                    Ctl::Next
                }
            }),
            Op::IncJLt { a, b, t } => Box::new(move |s: &mut St| {
                s.fuel -= 1;
                match (num(s.regs[a as usize]), num(s.regs[b as usize])) {
                    (Some(x), Some(y)) => {
                        s.regs[a as usize] = Value::num(x + 1.);
                        if x + 1. < y {
                            Ctl::Jump(t as usize)
                        } else {
                            Ctl::Next
                        }
                    }
                    _ => Ctl::Fail,
                }
            }),
            Op::GetIdx { d, o, i } => Box::new(move |s: &mut St| {
                let (ov, iv) = (s.regs[o as usize], s.regs[i as usize]);
                let (Some(ah), Some(x)) = (ov.as_obj(), num(iv)) else { return Ctl::Fail };
                let ah = ah as usize;
                if h_kind(s.words[ah].as_raw()) != K_ARR {
                    return Ctl::Fail;
                }
                let k = x as u32;
                if k as f64 != x || k >= s.words[ah + ARR_LEN].num_unchecked() as u32 {
                    return Ctl::Fail;
                }
                let v = s.words[s.words[ah + ARR_ELEMS].as_raw() as u32 as usize + 1 + k as usize];
                if v == hole() {
                    return Ctl::Fail;
                }
                s.regs[d as usize] = v;
                Ctl::Next
            }),
            Op::GetProp { d, o, site } => Box::new(move |s: &mut St| {
                let Some(oh) = s.regs[o as usize].as_obj() else { return Ctl::Fail };
                let oh = oh as usize;
                let sh = h_shape(s.words[oh].as_raw());
                for e in &s.caches[site as usize].e {
                    if e.shape == sh && e.kind == 0 {
                        s.regs[d as usize] = s.words[oh + e.off as usize];
                        return Ctl::Next;
                    }
                }
                let atom = s.sites[site as usize];
                match get_miss(s.words, s.shapes, &mut s.caches[site as usize], s.stats, oh, atom) {
                    Some((holder, slot, 0)) => {
                        s.regs[d as usize] = read_slot(s.words, holder, slot);
                        Ctl::Next
                    }
                    _ => Ctl::Fail,
                }
            }),
            Op::SetProp { o, s: r, site } => Box::new(move |s: &mut St| {
                let Some(oh) = s.regs[o as usize].as_obj() else { return Ctl::Fail };
                let oh = oh as usize;
                let sh = h_shape(s.words[oh].as_raw());
                for e in &s.caches[site as usize].e {
                    if e.shape == sh && e.kind == 0 {
                        s.words[oh + e.off as usize] = s.regs[r as usize];
                        return Ctl::Next;
                    }
                }
                let atom = s.sites[site as usize];
                match lookup(s.words, s.shapes, oh, atom) {
                    Some((holder, slot, 0)) if holder == oh && slot < h_cap(s.words[oh].as_raw()) => {
                        let c = &mut s.caches[site as usize];
                        let i = c.next as usize % WAYS;
                        c.e[i] = Entry { shape: sh, kind: 0, off: (SLOT0 + slot) as u32, holder: Value::UNDEFINED, hshape: 0 };
                        c.next = c.next.wrapping_add(1);
                        s.words[oh + SLOT0 + slot] = s.regs[r as usize];
                        Ctl::Next
                    }
                    _ => Ctl::Fail,
                }
            }),
            Op::Ret { s: r } => Box::new(move |s: &mut St| Ctl::Ret(s.regs[r as usize])),
            Op::Jmp { t } => Box::new(move |_: &mut St| Ctl::Jump(t as usize)),
            _ => return None,
        };
        out.push(th);
    }
    Some(out)
}

impl Vm {
    /// Runs `main` (closure-threaded) if every instruction is covered.
    pub fn run_threaded(&mut self, ops: &[Th], fuel: i64) -> Outcome {
        let clo = self.roots[R_MAIN];
        let Vm { prog, h, shapes, regs, caches, stats, fuel_left, fuel_given, .. } = self;
        let mut st = St { regs: &mut regs[..WINDOW], words: &mut h.words, caches, shapes, sites: &prog.sites, stats, clo, fuel };
        let mut pc = 0;
        let out = loop {
            if st.fuel <= 0 {
                break Outcome::Fuel;
            }
            st.fuel -= 1;
            match ops[pc](&mut st) {
                Ctl::Next => pc += 1,
                Ctl::Jump(t) => pc = t,
                Ctl::Ret(v) => break Outcome::Done(v),
                Ctl::Fail => break Outcome::Error(Error::Unsupported("outside the threaded subset")),
            }
        };
        *fuel_given += fuel;
        *fuel_left += st.fuel;
        out
    }
}
