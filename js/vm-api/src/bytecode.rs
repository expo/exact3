//! Operands are unsigned bytes, or little-endian u32s following a wide prefix.
//! Branches and handler ranges address byte offsets relative to their function.
//! A Span followed by Count names consecutive caller registers. Call copies
//! that window to callee registers starting at zero. CallMethod prepends its
//! receiver. NewClosure stores the window as its indexed upvalues.
//! PushTry and PopTry mark lexical regions for the assembler. The handler
//! table determines unwinding, including throws from a called function.
//! S2 compiled calls use CallMethod with an explicit receiver (undefined for
//! a bare call). RestArgs copies the original arguments from its immediate
//! index. CallExport forwards a host export's original arguments, prepending
//! undefined. LoadClosure names the function expression itself.
//! NewClass takes a constructor and base class. NewInstance allocates from
//! its prototype. Constructor resolves an inherited default constructor and
//! ConstructorResult selects its object result or the allocated receiver.
//! GetSuper reads from a base prototype with a separate getter receiver.
//! IteratorStep writes the element, advances the index and writes the done
//! flag. CheckBinding compares a value against the private uninitialized
//! sentinel global and throws an instance of the supplied ReferenceError class.
use crate::BuiltinUnit;
pub const MAGIC: &[u8; 4] = b"EXJS";
pub const VERSION: u32 = 1;
/// Version 4 charges an append by the words it adds, and at growth by the
/// words it copies. Version 5 installs the intrinsic identities appended
/// after version 4 (`Array.prototype.at`). Version 6 evaluates a string
/// constant to the string it last made until a collection runs, so fewer
/// records are made and the collector, which is charged by the records it
/// visits, runs at other points. A checkpoint written under an earlier
/// version keeps that version's charges, allocations and intrinsic inventory.
/// Version 7 keeps an object's symbol-keyed properties in its shape, so the
/// first one no longer makes the object a dictionary.
pub const FUEL_VERSION: u32 = 7;
pub const WIDE: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    Reg,
    Span,
    Count,
    Imm,
    Bool,
    Const,
    Key,
    Func,
    Upvalue,
    Global,
    Shape,
    Target,
    Handler,
    Site,
}
use Operand::*;
macro_rules! isa {
    ($($op:ident ($($arg:ident),*)),* $(,)?) => {
        #[derive(Debug,Copy,Clone,PartialEq,Eq)]
        #[repr(u8)]
        pub enum Op { $($op),* }
        impl Op {
            pub const ALL: &'static [Self] = &[$(Self::$op),*];

            pub fn decode(byte:u8)->Option<Self> {
                Self::ALL.get(usize::from(byte)).copied()
            }
            pub fn operands(self)-> &'static [Operand] {
                match self { $(Self::$op=> &[$($arg),*]),* }
            }
        }
    }
}
isa! {
    LoadConst(Reg,Const), LoadInt(Reg,Imm), LoadUndef(Reg), LoadNull(Reg), LoadBool(Reg,Bool), Move(Reg,Reg),
    Add(Reg,Reg,Reg), Sub(Reg,Reg,Reg), Mul(Reg,Reg,Reg), Div(Reg,Reg,Reg), Mod(Reg,Reg,Reg),
    Neg(Reg,Reg), BitAnd(Reg,Reg,Reg), BitOr(Reg,Reg,Reg), BitXor(Reg,Reg,Reg),
    Shl(Reg,Reg,Reg), Shr(Reg,Reg,Reg), UShr(Reg,Reg,Reg), Not(Reg,Reg),
    Eq(Reg,Reg,Reg), StrictEq(Reg,Reg,Reg), Lt(Reg,Reg,Reg), Le(Reg,Reg,Reg), Gt(Reg,Reg,Reg), Ge(Reg,Reg,Reg),
    TypeOf(Reg,Reg), Jump(Target), JumpIfFalse(Reg,Target), JumpIfTrue(Reg,Target),
    Return(Reg), Throw(Reg), PushTry(Handler), PopTry(),
    NewCell(Reg,Reg), LoadCell(Reg,Reg), StoreCell(Reg,Reg), NewClosure(Reg,Func,Span,Count), LoadUpvalue(Reg,Upvalue),
    LoadGlobal(Reg,Global), StoreGlobal(Global,Reg),
    NewObject(Reg,Shape), GetProp(Reg,Reg,Key,Site), SetProp(Reg,Key,Reg,Site), GetElem(Reg,Reg,Reg),
    SetElem(Reg,Reg,Reg), DeleteProp(Reg,Reg,Key), NewArray(Reg), ArrayPush(Reg,Reg), ArrayLen(Reg,Reg),
    Call(Reg,Reg,Span,Count), CallMethod(Reg,Reg,Reg,Span,Count), CallBuiltin(Reg,Imm,Span,Count), HostCall(Reg,Imm,Span,Count),
    NewPromise(Reg), ResolvePromise(Reg,Reg), RejectPromise(Reg,Reg), PromiseThen(Reg,Reg,Reg), QueueMicrotask(Reg),
    NewArrayBuffer(Reg,Reg), NewUint8Array(Reg,Reg), TypedArrayGet(Reg,Reg,Reg), TypedArraySet(Reg,Reg,Reg),
    BufferByteLen(Reg,Reg), DataViewGetF64(Reg,Reg,Reg),
    NewWeakMap(Reg), WeakMapSet(Reg,Reg,Reg), WeakMapGet(Reg,Reg,Reg), NewWeakSet(Reg), WeakSetAdd(Reg,Reg),
    NewWeakRef(Reg,Reg), WeakRefDeref(Reg,Reg), NewFinalizationRegistry(Reg,Reg), FinalizationRegister(Reg,Reg,Reg),
    StrConcat(Reg,Reg,Reg), StrCharCodeAt(Reg,Reg,Reg), StrSlice(Reg,Reg,Reg,Reg), StrLen(Reg,Reg), CheckFuel(),
    ToNumber(Reg,Reg), HasProperty(Reg,Reg,Reg), DeleteElem(Reg,Reg,Reg),
    RestArgs(Reg,Imm), CallExport(Reg,Reg), LoadClosure(Reg),
    NewClass(Reg,Reg,Reg), NewInstance(Reg,Reg), Constructor(Reg,Reg),
    ConstructorResult(Reg,Reg,Reg), Getter(Reg,Reg), InstanceOf(Reg,Reg,Reg),
    RegistrySymbol(Reg,Reg,Reg), IteratorStep(Reg,Reg,Reg,Reg), CheckBinding(Reg,Global,Global), GetSuper(Reg,Reg,Reg,Reg), IsObject(Reg,Reg), TypedGlobal(Reg,Key), CoreGlobal(Reg,Key), CallConstructor(Reg,Reg,Reg,Span,Count), ArrayHole(Reg), ErrorConstructor(Reg,Key),
    RegExpGlobal(Reg), RegExpLiteral(Reg,Key,Key),
    ToNumeric(Reg,Reg), Increment(Reg,Reg,Reg), Decrement(Reg,Reg,Reg), BitNot(Reg,Reg), BigIntLiteral(Reg,Key),
    NewModuleNamespace(Reg,Span,Count),
    CheckImportOptions(Reg),

}
#[derive(Clone, Debug)]
pub enum Constant {
    Number(f64),
    String(Vec<u8>),
}
#[derive(Clone, Copy, Debug)]
pub struct HandlerRange {
    pub start: u32,
    pub end: u32,
    pub handler_pc: u32,
    pub catch_reg: u32,
}
#[derive(Clone, Debug)]
pub struct Function {
    /// An empty name denotes a private function.
    pub name: String,
    pub reg_count: u32,
    pub upvalues: u32,
    pub sites: u32,
    pub handlers: Vec<HandlerRange>,
    pub code: Vec<u8>,
}
impl Function {
    pub fn new(name: &str, reg_count: u32) -> Self {
        Self {
            name: name.into(),
            reg_count,
            upvalues: 0,
            sites: 0,
            handlers: vec![],
            code: vec![],
        }
    }
    /// Returns the byte offset of the instruction. Use emit_wide for forward branch fixups.
    pub fn emit(&mut self, op: Op, args: &[u32]) -> u32 {
        self.instruction(op, args, args.iter().any(|&v| v > 255))
    }
    pub fn emit_wide(&mut self, op: Op, args: &[u32]) -> u32 {
        self.instruction(op, args, true)
    }
    fn instruction(&mut self, op: Op, args: &[u32], wide: bool) -> u32 {
        assert_eq!(
            op.operands().len(),
            args.len(),
            "wrong assembler operand count"
        );
        let offset = self.code.len() as u32;
        if wide {
            self.code.push(WIDE)
        }
        self.code.push(op as u8);
        for &a in args {
            if wide {
                self.code.extend(a.to_le_bytes())
            } else {
                self.code.push(a as u8)
            }
        }
        offset
    }
}
#[derive(Clone, Debug)]
pub struct BytecodeArtifact {
    pub required_units: u32,
    pub globals: u32,
    pub constants: Vec<Constant>,
    pub shapes: Vec<Vec<u32>>,
    pub functions: Vec<Function>,
}
impl BytecodeArtifact {
    pub fn new(functions: Vec<Function>) -> Self {
        Self {
            required_units: BuiltinUnit::Core as u32,
            globals: 0,
            constants: vec![],
            shapes: vec![vec![]],
            functions,
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        fn word(out: &mut Vec<u8>, n: u32) {
            out.extend(n.to_le_bytes())
        }
        fn blob(out: &mut Vec<u8>, b: &[u8]) {
            word(out, b.len() as u32);
            out.extend_from_slice(b)
        }
        let mut out = MAGIC.to_vec();
        for n in [
            VERSION,
            FUEL_VERSION,
            self.required_units,
            self.globals,
            self.constants.len() as u32,
        ] {
            word(&mut out, n)
        }
        for c in &self.constants {
            match c {
                Constant::Number(n) => {
                    out.push(0);
                    out.extend(n.to_bits().to_le_bytes())
                }
                Constant::String(s) => {
                    out.push(1);
                    blob(&mut out, s)
                }
            }
        }
        word(&mut out, self.shapes.len() as u32);
        for s in &self.shapes {
            word(&mut out, s.len() as u32);
            for &k in s {
                word(&mut out, k)
            }
        }
        word(&mut out, self.functions.len() as u32);
        for f in &self.functions {
            blob(&mut out, f.name.as_bytes());
            for n in [f.reg_count, f.upvalues, f.sites, f.handlers.len() as u32] {
                word(&mut out, n)
            }
            for h in &f.handlers {
                for n in [h.start, h.end, h.handler_pc, h.catch_reg] {
                    word(&mut out, n)
                }
            }
            blob(&mut out, &f.code);
        }
        out
    }
}

/// FIPS 180-4 SHA-256 over `data` (pure safe Rust, no external dependency).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, b) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Computes `(module_digest, header_digest, per_function_body_hashes)` from
/// encoded bytecode wire bytes. Both the build-time Rust translator and the
/// runtime loader use this to bind compiled functions and detect updates.
pub fn artifact_digests(bytes: &[u8]) -> Option<([u8; 32], [u8; 32], Vec<[u8; 32]>)> {
    let mut pos = 0usize;
    let take = |pos: &mut usize, n: usize| -> Option<&[u8]> {
        let end = pos.checked_add(n)?;
        let s = bytes.get(*pos..end)?;
        *pos = end;
        Some(s)
    };
    let word = |pos: &mut usize| -> Option<u32> {
        let b = take(pos, 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if take(&mut pos, 4)? != MAGIC {
        return None;
    }
    let _ver = word(&mut pos)?;
    let _fuel_ver = word(&mut pos)?;
    let _units = word(&mut pos)?;
    let _globals = word(&mut pos)?;
    let nconst = word(&mut pos)?;
    for _ in 0..nconst {
        match take(&mut pos, 1)?[0] {
            0 => {
                take(&mut pos, 8)?;
            }
            1 => {
                let len = word(&mut pos)? as usize;
                take(&mut pos, len)?;
            }
            _ => return None,
        }
    }
    let nshapes = word(&mut pos)?;
    for _ in 0..nshapes {
        let nk = word(&mut pos)? as usize;
        take(&mut pos, nk.checked_mul(4)?)?;
    }
    let nfuncs = word(&mut pos)?;
    let header_end = pos;
    let mut body_hashes = Vec::with_capacity(nfuncs as usize);
    for _ in 0..nfuncs {
        let fn_start = pos;
        let name_len = word(&mut pos)? as usize;
        take(&mut pos, name_len)?;
        let _regs = word(&mut pos)?;
        let _upvals = word(&mut pos)?;
        let _sites = word(&mut pos)?;
        let nh = word(&mut pos)? as usize;
        take(&mut pos, nh.checked_mul(16)?)?;
        let clen = word(&mut pos)? as usize;
        take(&mut pos, clen)?;
        body_hashes.push(sha256(&bytes[fn_start..pos]));
    }
    if pos != bytes.len() {
        return None;
    }
    Some((sha256(bytes), sha256(&bytes[..header_end]), body_hashes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_wide_operand_is_not_truncated() {
        let mut f = Function::new("", 300);
        f.emit(Op::Move, &[256, 2]);
        assert_eq!(f.code, [WIDE, Op::Move as u8, 0, 1, 0, 0, 2, 0, 0, 0]);
    }
    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256(b""),
            [
                0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
                0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
                0x78, 0x52, 0xb8, 0x55
            ]
        );
        assert_eq!(
            sha256(b"abc"),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
                0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
                0xf2, 0x00, 0x15, 0xad
            ]
        );
    }
}
