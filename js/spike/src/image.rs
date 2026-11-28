//! The image: the whole realm state as bytes, little-endian, fixed-width,
//! no pointer and no `usize`. Inline caches are not in it; a restored realm
//! starts with empty caches, which change no answer and no fuel count.

use crate::asm::Program;
use crate::realm::*;
use crate::value::Value;
use std::rc::Rc;

const MAGIC: &[u8; 4] = b"XSPK";
const VERSION: u32 = 1;

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, x: u8) {
        self.0.push(x)
    }
    fn u32(&mut self, x: u32) {
        self.0.extend_from_slice(&x.to_le_bytes())
    }
    fn u64(&mut self, x: u64) {
        self.0.extend_from_slice(&x.to_le_bytes())
    }
    fn v(&mut self, v: Value) {
        self.u64(v.bits())
    }
}

struct R<'a>(&'a [u8]);
impl R<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        if self.0.len() < n {
            return Err(Error::Image("truncated"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn v(&mut self) -> Result<Value, Error> {
        Ok(Value::from_bits(self.u64()?))
    }
    fn len(&mut self, max: usize) -> Result<usize, Error> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(Error::Image("length"));
        }
        Ok(n)
    }
}

impl Vm {
    pub fn image(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        w.0.extend_from_slice(MAGIC);
        w.u32(VERSION);
        w.u64(self.prog.digest());
        w.u32(self.h.words.len() as u32);
        for v in &self.h.words {
            w.u64(v.as_raw_bits());
        }
        w.u32(self.shapes.len() as u32);
        for s in &self.shapes {
            w.v(s.proto);
            w.u8(s.cap);
            w.u32(s.keys.len() as u32);
            for k in &s.keys {
                w.u32(k.0);
                w.u8(k.1);
            }
            w.u32(s.trans.len() as u32);
            for t in &s.trans {
                w.u32(t.0);
                w.u8(t.1);
                w.u32(t.2);
            }
        }
        w.u32(self.roots.len() as u32);
        for r in &self.roots {
            w.v(*r);
        }
        w.u32(self.lit_shapes.len() as u32);
        for s in &self.lit_shapes {
            w.u32(*s);
        }
        let extent = self
            .frames
            .iter()
            .map(|f| f.base as usize + self.prog.funcs[f.fid as usize].nregs as usize)
            .max()
            .unwrap_or(0);
        w.u32(extent as u32);
        for r in &self.regs[..extent] {
            w.v(*r);
        }
        w.u32(self.frames.len() as u32);
        for f in &self.frames {
            w.u32(f.fid);
            w.u32(f.pc);
            w.u32(f.base);
            w.u8(f.ret);
            w.u8(f.kind as u8);
            w.v(f.clo);
            w.v(f.gen);
        }
        w.u64(self.fuel_left as u64);
        w.u64(self.fuel_given as u64);
        w.u32(self.h.next_gc as u32);
        w.u32(self.h.limit as u32);
        w.u32(self.h.since as u32);
        w.u32(self.h.window as u32);
        w.0
    }

    /// A realm from an image of a realm running `prog`. Every handle, length
    /// and index is checked before the realm runs.
    pub fn restore(prog: Rc<Program>, bytes: &[u8]) -> Result<Vm, Error> {
        let mut r = R(bytes);
        if r.take(4)? != MAGIC || r.u32()? != VERSION {
            return Err(Error::Image("not a spike image"));
        }
        if r.u64()? != prog.digest() {
            return Err(Error::Image("another program"));
        }
        let n = r.len(1 << 28)?;
        let mut words = Vec::with_capacity(n);
        for _ in 0..n {
            words.push(Value::from_bits(r.u64()?));
        }
        let ns = r.len(1 << 24)?;
        let mut shapes = Vec::with_capacity(ns);
        for _ in 0..ns {
            let proto = r.v()?;
            let cap = r.u8()?;
            let nk = r.len(1 << 16)?;
            let mut keys = Vec::with_capacity(nk);
            for _ in 0..nk {
                keys.push((r.u32()?, r.u8()?));
            }
            let nt = r.len(1 << 16)?;
            let mut trans = Vec::with_capacity(nt);
            for _ in 0..nt {
                trans.push((r.u32()?, r.u8()?, r.u32()?));
            }
            shapes.push(Shape { proto, cap, keys, trans });
        }
        let nr = r.len(1 << 16)?;
        let roots = (0..nr).map(|_| r.v()).collect::<Result<Vec<_>, _>>()?;
        let nl = r.len(1 << 16)?;
        let lit_shapes = (0..nl).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
        let extent = r.len(1 << 24)?;
        let mut regs = (0..extent).map(|_| r.v()).collect::<Result<Vec<_>, _>>()?;
        let nf = r.len(MAX_FRAMES + 1)?;
        let mut frames = Vec::with_capacity(nf);
        for _ in 0..nf {
            let fid = r.u32()?;
            let pc = r.u32()?;
            let base = r.u32()?;
            let ret = r.u8()?;
            let kind = match r.u8()? {
                0 => FrameKind::Entry,
                1 => FrameKind::Normal,
                2 => FrameKind::Construct,
                3 => FrameKind::Gen,
                _ => return Err(Error::Image("frame kind")),
            };
            let f = prog.funcs.get(fid as usize).ok_or(Error::Image("function"))?;
            if pc as usize >= f.code.len() || base as usize + f.nregs as usize > extent {
                return Err(Error::Image("frame"));
            }
            frames.push(Frame { fid, pc, base, ret, kind, clo: r.v()?, gen: r.v()? });
        }
        let fuel_left = r.u64()? as i64;
        let fuel_given = r.u64()? as i64;
        let next_gc = r.u32()? as usize;
        let limit = r.u32()? as usize;
        let since = r.u32()? as usize;
        let window = r.u32()? as usize;
        if !r.0.is_empty() {
            return Err(Error::Image("trailing bytes"));
        }
        validate(&words, &shapes, &roots, &regs, &frames, &lit_shapes)?;
        regs.resize(extent + 4 * WINDOW, Value::UNDEFINED);
        let nsites = prog.sites.len();
        Ok(Vm {
            prog,
            h: Heap { free: crate::sweep::free_lists(&words), words, spare: vec![], next_gc, limit, stress: false, since, window },
            shapes,
            roots,
            lit_shapes,
            regs,
            frames,
            fuel_left,
            fuel_given,
            caches: vec![EMPTY_CACHE; nsites],
            stats: Stats::default(),
        })
    }
}

/// Every record's size stays inside the arena, every handle names a record
/// start, every shape id exists.
fn validate(words: &[Value], shapes: &[Shape], roots: &[Value], regs: &[Value], frames: &[Frame], lits: &[u32]) -> Result<(), Error> {
    let mut start = vec![false; words.len()];
    let mut i = 1;
    while i < words.len() {
        let hw = words[i].as_raw_bits();
        let n = h_size(hw);
        if n == 0 || i + n > words.len() || h_shape(hw) as usize >= shapes.len().max(1) || !((1..=8).contains(&h_kind(hw)) || h_kind(hw) == K_FREE) {
            return Err(Error::Image("record"));
        }
        start[i] = true;
        i += n;
    }
    let live: Vec<bool> = (0..words.len()).map(|i| start[i] && h_kind(words[i].as_raw_bits()) != K_FREE).collect();
    let ok = |v: Value| v.as_obj().is_none_or(|h| live.get(h as usize).copied().unwrap_or(false));
    let mut i = 1;
    while i < words.len() {
        let n = h_size(words[i].as_raw_bits());
        if h_kind(words[i].as_raw_bits()) != K_FREE && !words[i + 1..i + n].iter().all(|v| ok(*v)) {
            return Err(Error::Image("handle"));
        }
        i += n;
    }
    let all = roots.iter().chain(regs).chain(shapes.iter().map(|s| &s.proto)).copied().chain(frames.iter().flat_map(|f| [f.clo, f.gen]));
    for v in all {
        if !ok(v) {
            return Err(Error::Image("handle"));
        }
    }
    if lits.iter().any(|s| *s as usize >= shapes.len()) || shapes.iter().any(|s| s.trans.iter().any(|t| t.2 as usize >= shapes.len())) {
        return Err(Error::Image("shape"));
    }
    Ok(())
}

impl Value {
    /// The word as stored: a header word's raw bits, a value's encoding.
    pub fn as_raw_bits(self) -> u64 {
        self.as_raw()
    }
}
