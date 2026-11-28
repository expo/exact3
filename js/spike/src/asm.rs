//! The instruction set and a hand assembler. Bytecode is written by hand in
//! Rust: each kernel's functions are what a good compiler would emit.

/// One instruction: fixed width (six bytes), decoded by one `match`.
/// Registers are `u8` indices into the frame's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Mov { d: u8, s: u8 },
    LoadI { d: u8, i: i16 },
    LoadK { d: u8, k: u16 },
    LoadUndef { d: u8 },
    LoadNull { d: u8 },
    /// The running closure's environment.
    GetEnv { d: u8 },
    LoadEnv { d: u8, e: u8, i: u8 },
    StoreEnv { e: u8, i: u8, s: u8 },
    /// A fresh environment of `n` slots whose parent is register `p`.
    NewEnv { d: u8, p: u8, n: u8 },
    Add { d: u8, a: u8, b: u8 },
    Sub { d: u8, a: u8, b: u8 },
    Mul { d: u8, a: u8, b: u8 },
    AddI { d: u8, a: u8, i: i8 },
    Inc { d: u8, s: u8 },
    BitAnd { d: u8, a: u8, b: u8 },
    BitAndI { d: u8, a: u8, i: u8 },
    Lt { d: u8, a: u8, b: u8 },
    Jmp { t: u16 },
    JTrue { c: u8, t: u16 },
    JFalse { c: u8, t: u16 },
    JLt { a: u8, b: u8, t: u16 },
    JNLt { a: u8, b: u8, t: u16 },
    JGe { a: u8, b: u8, t: u16 },
    JStrictEq { a: u8, b: u8, t: u16 },
    JStrictNe { a: u8, b: u8, t: u16 },
    /// Superinstruction: `a += 1; if a < b goto t`.
    IncJLt { a: u8, b: u8, t: u16 },
    /// `LoadEnv` fused with the `Call`/`CallM` after it, which stays in the
    /// code: the fast path (an ordinary closure) runs both and skips it;
    /// otherwise only the load runs and the call follows as written.
    LoadEnvF { d: u8, e: u8, i: u8 },
    /// `GetProp` fused with the `CallM` after it, the same way: the fast path
    /// is a cached data property holding an ordinary closure.
    GetPropF { d: u8, o: u8, site: u16 },
    /// `d = o.<site's name>` through the site's inline cache.
    GetProp { d: u8, o: u8, site: u16 },
    SetProp { o: u8, s: u8, site: u16 },
    GetIdx { d: u8, o: u8, i: u8 },
    /// `d = o[i]` with an immediate index.
    GetIdxI { d: u8, o: u8, i: u8 },
    SetIdx { o: u8, i: u8, s: u8 },
    /// An object of the literal's shape, slots from registers `first..`.
    NewObj { d: u8, lit: u16, first: u8 },
    NewArr { d: u8, first: u8, n: u8 },
    Closure { d: u8, f: u16, e: u8 },
    /// Call `f` with `this` undefined and arguments in `s+1..`; the callee's
    /// window begins at `s`.
    Call { d: u8, f: u8, s: u8, argc: u8 },
    /// The same with `this` already in `s`.
    CallM { d: u8, f: u8, s: u8, argc: u8 },
    New { d: u8, f: u8, s: u8, argc: u8 },
    Ret { s: u8 },
    /// Yield `s`; on resumption the sent value lands in `d`.
    Yield { d: u8, s: u8 },
    /// A host call: the host sees the arguments and the exact fuel spent.
    Host { d: u8, op: u8, s: u8, argc: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Generator,
    Ctor,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: &'static str,
    pub code: Vec<Op>,
    pub consts: Vec<f64>,
    pub nregs: u8,
    pub nparams: u8,
    pub kind: Kind,
    /// For each instruction, the length of the block it leads (block fuel).
    pub cost: Vec<u32>,
}

/// An immutable program: functions, names, literal shapes and sites.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub funcs: Vec<Func>,
    pub atoms: Vec<&'static str>,
    /// Each object literal's keys, in order.
    pub lits: Vec<Vec<u32>>,
    /// Each property site's name.
    pub sites: Vec<u32>,
}

impl Program {
    /// A program with the names every realm's intrinsics use.
    pub fn base() -> Program {
        let mut p = Program::default();
        for a in ["value", "done", "next", "values"] {
            p.atom(a);
        }
        p
    }
    pub fn atom(&mut self, s: &'static str) -> u32 {
        if let Some(i) = self.atoms.iter().position(|a| *a == s) {
            return i as u32;
        }
        self.atoms.push(s);
        (self.atoms.len() - 1) as u32
    }
    pub fn site(&mut self, s: &'static str) -> u16 {
        let a = self.atom(s);
        self.sites.push(a);
        (self.sites.len() - 1) as u16
    }
    pub fn lit(&mut self, keys: &[&'static str]) -> u16 {
        let k = keys.iter().map(|s| self.atom(s)).collect();
        self.lits.push(k);
        (self.lits.len() - 1) as u16
    }
    /// A digest of the program, carried by an image so it restores only
    /// against the program it was taken from.
    pub fn digest(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |b: &[u8]| {
            for x in b {
                h ^= *x as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        };
        for f in &self.funcs {
            eat(format!("{:?}{:?}{}{}{:?}", f.code, f.consts, f.nregs, f.nparams, f.kind).as_bytes());
        }
        eat(format!("{:?}{:?}{:?}", self.atoms, self.lits, self.sites).as_bytes());
        h
    }
}

/// A label: a jump target bound later.
#[derive(Clone, Copy)]
pub struct Label(usize);

pub struct Asm {
    code: Vec<Op>,
    consts: Vec<f64>,
    labels: Vec<Option<u16>>,
    fixups: Vec<(usize, usize)>,
    /// Emit superinstructions where a pair allows.
    pub fuse: bool,
}

impl Asm {
    pub fn new(fuse: bool) -> Asm {
        Asm { code: vec![], consts: vec![], labels: vec![], fixups: vec![], fuse }
    }
    pub fn op(&mut self, op: Op) -> &mut Self {
        self.code.push(op);
        self
    }
    pub fn k(&mut self, d: u8, x: f64) -> &mut Self {
        if x.fract() == 0. && x.abs() < 32768. && !(x == 0. && x.is_sign_negative()) {
            return self.op(Op::LoadI { d, i: x as i16 });
        }
        let k = match self.consts.iter().position(|c| c.to_bits() == x.to_bits()) {
            Some(k) => k,
            None => {
                self.consts.push(x);
                self.consts.len() - 1
            }
        };
        self.op(Op::LoadK { d, k: k as u16 })
    }
    pub fn label(&mut self) -> Label {
        self.labels.push(None);
        Label(self.labels.len() - 1)
    }
    pub fn bind(&mut self, l: Label) -> &mut Self {
        self.labels[l.0] = Some(self.code.len() as u16);
        self
    }
    /// A jump-carrying op whose target is filled at `finish`.
    pub fn jump(&mut self, op: Op, l: Label) -> &mut Self {
        self.fixups.push((self.code.len(), l.0));
        self.op(op)
    }
    /// `a += 1; if a < b goto l`, fused when allowed.
    pub fn inc_jlt(&mut self, a: u8, b: u8, l: Label) -> &mut Self {
        if self.fuse {
            self.jump(Op::IncJLt { a, b, t: 0 }, l)
        } else {
            self.op(Op::Inc { d: a, s: a });
            self.jump(Op::JLt { a, b, t: 0 }, l)
        }
    }
    pub fn finish(mut self, name: &'static str, nparams: u8, nregs: u8, kind: Kind) -> Func {
        for (at, l) in std::mem::take(&mut self.fixups) {
            let t = self.labels[l].expect("unbound label");
            set_target(&mut self.code[at], t);
        }
        // Block fuel needs every leader entered by a transfer: a leader that
        // straight-line code falls into gets an explicit jump before it.
        let mut code = insert_fall_jumps(self.code);
        if self.fuse {
            for i in 0..code.len().saturating_sub(1) {
                let callee = match code[i + 1] {
                    Op::Call { f, .. } | Op::CallM { f, .. } => Some(f),
                    _ => None,
                };
                code[i] = match (code[i], callee) {
                    (Op::LoadEnv { d, e, i }, Some(f)) if f == d => Op::LoadEnvF { d, e, i },
                    (Op::GetProp { d, o, site }, Some(f)) if f == d && matches!(code[i + 1], Op::CallM { .. }) => Op::GetPropF { d, o, site },
                    (op, _) => op,
                };
            }
        }
        let cost = block_costs(&code);
        Func { name, code, consts: self.consts, nregs, nparams, kind, cost }
    }
}

fn target(op: &Op) -> Option<u16> {
    match *op {
        Op::Jmp { t }
        | Op::JTrue { t, .. }
        | Op::JFalse { t, .. }
        | Op::JLt { t, .. }
        | Op::JNLt { t, .. }
        | Op::JGe { t, .. }
        | Op::JStrictEq { t, .. }
        | Op::JStrictNe { t, .. }
        | Op::IncJLt { t, .. } => Some(t),
        _ => None,
    }
}

fn set_target(op: &mut Op, to: u16) {
    match op {
        Op::Jmp { t }
        | Op::JTrue { t, .. }
        | Op::JFalse { t, .. }
        | Op::JLt { t, .. }
        | Op::JNLt { t, .. }
        | Op::JGe { t, .. }
        | Op::JStrictEq { t, .. }
        | Op::JStrictNe { t, .. }
        | Op::IncJLt { t, .. } => *t = to,
        _ => panic!("not a jump"),
    }
}

/// Ends a block: control does not fall through to the next instruction
/// unconditionally.
fn ends_block(op: &Op) -> bool {
    target(op).is_some() || matches!(op, Op::Ret { .. })
}

fn insert_fall_jumps(code: Vec<Op>) -> Vec<Op> {
    let mut leader = vec![false; code.len() + 1];
    for op in &code {
        if let Some(t) = target(op) {
            leader[t as usize] = true;
        }
    }
    let needs: Vec<usize> = (1..code.len())
        .filter(|&i| leader[i] && !ends_block(&code[i - 1]))
        .collect();
    if needs.is_empty() {
        return code;
    }
    // Map old indices to new ones, then rewrite targets.
    let mut map = vec![0u16; code.len() + 1];
    let mut n = 0usize;
    for i in 0..=code.len() {
        if needs.contains(&i) {
            n += 1;
        }
        map[i] = (i + n) as u16;
    }
    let mut out = Vec::with_capacity(code.len() + needs.len());
    for (i, op) in code.into_iter().enumerate() {
        if needs.contains(&i) {
            out.push(Op::Jmp { t: map[i] });
        }
        let mut op = op;
        if let Some(t) = target(&op) {
            set_target(&mut op, map[t as usize]);
        }
        out.push(op);
    }
    out
}

fn block_costs(code: &[Op]) -> Vec<u32> {
    let mut leader = vec![false; code.len()];
    if !code.is_empty() {
        leader[0] = true;
    }
    for (i, op) in code.iter().enumerate() {
        if let Some(t) = target(op) {
            leader[t as usize] = true;
            if i + 1 < code.len() {
                leader[i + 1] = true;
            }
        }
    }
    let mut cost = vec![0u32; code.len()];
    let mut i = 0;
    while i < code.len() {
        let mut j = i + 1;
        while j < code.len() && !leader[j] && !ends_block(&code[j - 1]) {
            j += 1;
        }
        // A fused instruction costs what its parts cost, so fusion never
        // changes a fuel count.
        cost[i] = code[i..j].iter().map(|op| if matches!(op, Op::IncJLt { .. }) { 2 } else { 1 }).sum();
        i = j;
    }
    cost
}
