//! Translates an artifact into fixed-width code: one 64-bit word an
//! instruction, with following words for operands that do not fit and for
//! the caches of property sites. Every instruction of the artifact becomes
//! one instruction here, in the same order.
use crate::decode::{decode, Inst};
use crate::heap::*;
use crate::value::*;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Constant, Op, Operand};

pub const X_HALT: u16 = 200;
pub const X_CTOR_FIX: u16 = 201;
pub const X_FUEL: u16 = 202;
pub const X_GET_OWN: u16 = 203;
pub const X_GET_PROTO: u16 = 204;
pub const X_GET_LEN: u16 = 205;
pub const X_SET_OWN: u16 = 206;
pub const X_SET_ADD: u16 = 207;
pub const X_GEN_FIX: u16 = 208;
pub const X_NOP: u16 = 209;
/// A read with two cached shapes; a slot code of zero is a property no
/// record on the chain has, good while the epoch stands.
pub const X_GET_TWO: u16 = 210;
/// A read at a site of many shapes, answered from the realm's table of
/// recent lookups.
pub const X_GET_MANY: u16 = 211;
/// A store at a site of many shapes, through the same table.
pub const X_SET_MANY: u16 = 212;
pub const OPS: usize = 213;
/// The adjacent pairs fused at load are numbered from `OPS` up, in the order
/// of `interp::FUSED`; the dispatch table holds a handler for each.
pub const PAIRS: usize = 16;
pub const HANDLERS: usize = OPS + PAIRS;
/// The instruction a first word's number names: a pair's number names its
/// first half, whose operands the word still holds.
#[inline(always)]
pub fn first_of(op: u16) -> u16 {
    if (op as usize) < OPS {
        op
    } else {
        crate::interp::FUSED[op as usize - OPS].0
    }
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Keep `CheckFuel`, `PushTry` and `PopTry` as instructions.
    pub keep_checks: bool,
    /// Charge fuel a block at a time.
    pub block_fuel: bool,
    /// Number the first word of each adjacent pair in `interp::FUSED` as
    /// the pair, for a table form whose handler runs both.
    pub fuse: bool,
}

/// Whether `op` writes its first operand without reading it; any other
/// operation's registers are all taken as read.
fn defines(op: Op) -> bool {
    use Op::*;
    !matches!(
        op,
        Jump | JumpIfFalse
            | JumpIfTrue
            | Return
            | Throw
            | PushTry
            | PopTry
            | StoreCell
            | StoreGlobal
            | SetProp
            | SetElem
            | ArrayPush
            | ResolvePromise
            | RejectPromise
            | QueueMicrotask
            | TypedArraySet
            | WeakMapSet
            | WeakSetAdd
            | FinalizationRegister
            | CheckFuel
            | CheckBinding
            | CheckImportOptions
            | DefineFields
            | SpreadObject
            | Suspend
            | ArrayHole
            | EnsureArray
            | DefineField
            | PrivateField
            | PrivateSet
    )
}
fn elided(op: Op) -> bool {
    matches!(op, Op::CheckFuel | Op::PushTry | Op::PopTry)
}
fn pushes_frame(op: Op) -> bool {
    matches!(
        op,
        Op::Call
            | Op::CallMethod
            | Op::CallExport
            | Op::CallConstructor
            | Op::Construct
            | Op::Suspend
    )
}
fn ends_block(op: Op) -> bool {
    matches!(
        op,
        Op::Jump | Op::JumpIfFalse | Op::JumpIfTrue | Op::Return | Op::Throw
    ) || pushes_frame(op)
}
fn words(op: Op) -> usize {
    use Op::*;
    match op {
        LoadInt | LoadUndef | LoadNull | LoadBool | Move | Add | Sub | Mul | Div | Mod | Neg
        | BitAnd | BitOr | BitXor | Shl | Shr | UShr | Not | Eq | StrictEq | Lt | Le | Gt | Ge
        | TypeOf | Jump | Return | Throw | NewCell | LoadCell | StoreCell | LoadUpvalue
        | LoadGlobal | StoreGlobal | GetElem | SetElem | NewArray | ArrayPush | ArrayLen
        | CheckFuel | PushTry | PopTry | LoadClosure | Increment | Decrement | IsObject
        | ToNumeric | ToNumber | BitNot | ArgumentCount | LazyArrayLen | EnsureArray
        | IsForwardingThunk | StrConcat | DefineField | PrivateField | PrivateGet | PrivateSet
        | PrivateHas | RegExpGlobal | ArrayHole => 1,
        GetProp | SetProp | CallConstructor => 4,
        LoadConst | JumpIfFalse | JumpIfTrue | CheckBinding | NewObject | Call | CallMethod
        | CallExport | NewClosure | CoreGlobal | Construct | Suspend | TypedGlobal => 2,
        _ => 3,
    }
}

struct Flow {
    live_in: Vec<u64>,
    after: Vec<u64>,
    words: usize,
}

fn liveness(
    code: &[Inst],
    index_of: &dyn Fn(u32) -> usize,
    handlers: &[[usize; 4]],
    nregs: u32,
) -> Flow {
    let words = (nregs as usize).div_ceil(64).max(1);
    let n = code.len();
    let mut live = vec![0u64; (n + 1) * words];
    let mut after = vec![0u64; n * words];
    let set = |bits: &mut [u64], r: u32| {
        if r < nregs {
            bits[r as usize / 64] |= 1 << (r % 64)
        }
    };
    let clear = |bits: &mut [u64], r: u32| {
        if r < nregs {
            bits[r as usize / 64] &= !(1 << (r % 64))
        }
    };
    loop {
        let mut changed = false;
        for i in (0..n).rev() {
            let inst = &code[i];
            let mut out = vec![0u64; words];
            let join = |out: &mut [u64], at: usize| {
                for (o, l) in out.iter_mut().zip(&live[at * words..(at + 1) * words]) {
                    *o |= l;
                }
            };
            match inst.op {
                Op::Jump => join(&mut out, index_of(inst.args[0])),
                Op::JumpIfFalse | Op::JumpIfTrue => {
                    join(&mut out, i + 1);
                    join(&mut out, index_of(inst.args[1]));
                }
                Op::Return | Op::Throw => {}
                _ => join(&mut out, i + 1),
            }
            let operands = inst.op.operands();
            let written = defines(inst.op) && operands.first() == Some(&Operand::Reg);
            if written {
                clear(&mut out, inst.args[0]);
            }
            for h in handlers {
                if (h[0]..h[1]).contains(&i) {
                    let mut at = vec![0u64; words];
                    join(&mut at, h[2]);
                    clear(&mut at, h[3] as u32);
                    for (o, a) in out.iter_mut().zip(&at) {
                        *o |= a;
                    }
                }
            }
            after[i * words..(i + 1) * words].copy_from_slice(&out);
            for (k, kind) in operands.iter().enumerate() {
                match kind {
                    Operand::Reg if !(written && k == 0) => set(&mut out, inst.args[k]),
                    Operand::Span => {
                        for r in inst.args[k]..inst.args[k] + inst.args[k + 1] {
                            set(&mut out, r);
                        }
                    }
                    _ => {}
                }
            }
            let at = &mut live[i * words..(i + 1) * words];
            if at != out.as_slice() {
                at.copy_from_slice(&out);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    live.truncate(n * words);
    Flow {
        live_in: live,
        after,
        words,
    }
}

impl Vm {
    /// Loads an artifact: its constants interned, its functions translated.
    pub unsafe fn load(&mut self, a: &BytecodeArtifact, options: Options) {
        let constants: Vec<V> = a
            .constants
            .iter()
            .map(|c| match c {
                Constant::Number(n) => num(*n),
                Constant::String(s) => self.intern(s),
            })
            .collect();
        let mut lit_shapes = vec![];
        for keys in &a.shapes {
            let mut atoms = vec![];
            for k in keys {
                atoms.push(self.atom_of(constants[*k as usize]));
            }
            lit_shapes.push(atoms);
        }
        self.lit_shapes = lit_shapes;
        self.global_list = vec![UNDEF; a.globals as usize + 8];
        self.globals = self.global_list.as_mut_ptr();
        // Two passes: sizes, so a function's code address is known to the
        // instructions that name it, then words.
        let decoded: Vec<Vec<Inst>> = a.functions.iter().map(decode).collect();
        let mut starts = vec![];
        let mut plans = vec![];
        let mut total = self.code.len();
        for (f, code) in a.functions.iter().zip(&decoded) {
            let plan = Plan::new(f, code, options);
            starts.push(total);
            total += plan.total;
            plans.push(plan);
        }
        assert!(total <= self.code.capacity(), "code area full");
        let base = self.code.as_mut_ptr();
        for (i, f) in a.functions.iter().enumerate() {
            let plan = &plans[i];
            self.bodies.push(Box::new(Body {
                code: base.add(starts[i]),
                nregs: f.reg_count,
                fill: plan.fill,
                entry_cost: plan.cost_at(0),
                keep_args: decoded[i]
                    .iter()
                    .any(|x| matches!(x.op, Op::RestArgs | Op::CallExport)),
                index: i as u32,
                words: plan.total as u32,
                handlers: plan.handlers.clone(),
                inst_of: plan.inst_of.clone(),
                live: plan.flow.live_in.clone(),
                after: plan.flow.after.clone(),
                live_words: plan.flow.words,
                elided: decoded[i].iter().map(|x| elided(x.op)).collect(),
            }));
            if !f.name.is_empty() {
                self.exports.push((f.name.clone(), i as u32));
            }
        }
        let first = self.bodies.len() - a.functions.len();
        for (i, code) in decoded.iter().enumerate() {
            let plan = &plans[i];
            for (n, inst) in code.iter().enumerate() {
                let [x, y, z, d, e] = inst.args;
                let reg = |r: u32| -> u64 {
                    assert!(r < 65536, "register out of range");
                    r as u64
                };
                let op = inst.op;
                let o = op as u64;
                if plan.fuel_before[n] != 0 {
                    self.emit(&[X_FUEL as u64 | (plan.fuel_before[n] as u64) << 32], 0, 0);
                }
                if elided(op) && !options.keep_checks {
                    continue;
                }
                let cost = plan.inst_cost[n];
                let suffix = plan.suffix[n];
                let rel = |target: u32| -> u64 {
                    let to = plan.label[plan.index(target)] as i64;
                    ((to - plan.word[n] as i64) as i32 as u32 as u64) << 32
                };
                let block = |target: u32| plan.cost_at(plan.index(target)) as u64;
                let cont = (plan.cost_at(n + 1) as u64) << 32;
                use Op::*;
                match op {
                    LoadConst => {
                        self.emit(&[o | reg(x) << 16, constants[y as usize]], cost, suffix)
                    }
                    LoadInt | LoadBool | LoadUpvalue | LoadGlobal => {
                        self.emit(&[o | reg(x) << 16 | (y as u64) << 32], cost, suffix)
                    }
                    StoreGlobal => self.emit(&[o | reg(y) << 16 | (x as u64) << 32], cost, suffix),
                    Jump => self.emit(&[o | block(x) << 16 | rel(x)], cost, suffix),
                    JumpIfFalse | JumpIfTrue => self.emit(
                        &[
                            o | reg(x) << 16 | rel(y),
                            block(y) | (plan.cost_at(n + 1) as u64) << 32,
                        ],
                        cost,
                        suffix,
                    ),
                    CheckBinding => self.emit(
                        &[o | reg(x) << 16 | (y as u64) << 32, z as u64],
                        cost,
                        suffix,
                    ),
                    GetProp => {
                        let atom = self.atom_of(constants[z as usize]) as u64;
                        self.emit(&[o | reg(x) << 16 | reg(y) << 32, atom, 0, 0], cost, suffix)
                    }
                    SetProp => {
                        let atom = self.atom_of(constants[y as usize]) as u64;
                        self.emit(&[o | reg(x) << 16 | reg(z) << 32, atom, 0, 0], cost, suffix)
                    }
                    NewObject => self.emit(&[o | reg(x) << 16, y as u64], cost, suffix),
                    Call => self.emit(
                        &[
                            o | reg(x) << 16 | reg(y) << 32 | reg(z) << 48,
                            d as u64 | cont,
                        ],
                        cost,
                        suffix,
                    ),
                    CallMethod => {
                        let windowed = z + 1 == d && plan.windowed(code, n);
                        self.emit(
                            &[
                                o | reg(x) << 16 | reg(y) << 32 | reg(z) << 48,
                                reg(d) | (e as u64 & 0x7fff) << 16 | (windowed as u64) << 31 | cont,
                            ],
                            cost,
                            suffix,
                        )
                    }
                    CallExport => self.emit(&[o | reg(x) << 16 | reg(y) << 32, cont], cost, suffix),
                    CallConstructor => self.emit(
                        &[
                            o | reg(x) << 16,
                            y as u64 | (z as u64) << 32,
                            d as u64 | (e as u64) << 32,
                            cont,
                        ],
                        cost,
                        suffix,
                    ),
                    NewClosure => {
                        let body = &*self.bodies[first + y as usize] as *const Body as u64;
                        self.emit(
                            &[o | reg(x) << 16 | reg(z) << 32 | reg(d) << 48, body],
                            cost,
                            suffix,
                        )
                    }
                    NewFunction => {
                        let body = &*self.bodies[first + y as usize] as *const Body as u64;
                        self.emit(
                            &[
                                o | reg(x) << 16 | reg(z) << 32 | reg(d) << 48,
                                body,
                                e as u64,
                            ],
                            cost,
                            suffix,
                        )
                    }
                    Construct => self.emit(
                        &[
                            o | reg(x) << 16 | reg(y) << 32 | reg(z) << 48,
                            reg(d) | (e as u64 & 0x7fff) << 16 | cont,
                        ],
                        cost,
                        suffix,
                    ),
                    Suspend => self.emit(
                        &[
                            o | reg(x) << 16 | reg(y) << 32 | reg(z) << 48,
                            e as u64 | cont,
                        ],
                        cost,
                        suffix,
                    ),
                    TypedGlobal => {
                        let name = self.bytes(constants[y as usize]).to_vec();
                        let v = self.core_global(&name);
                        self.emit(&[o | reg(x) << 16, v], cost, suffix)
                    }
                    CoreGlobal => {
                        let name = self.bytes(constants[y as usize]).to_vec();
                        let v = self.core_global(&name);
                        self.emit(&[o | reg(x) << 16, v], cost, suffix)
                    }
                    _ if words(op) == 1 => self.emit(
                        &[o | reg(x) << 16 | reg(y) << 32 | reg(z) << 48],
                        cost,
                        suffix,
                    ),
                    _ => {
                        // The general form: the first operand, then two
                        // words of two operands each. A key is its atom.
                        let (y, z) = match op {
                            DeleteProp => (y, self.atom_of(constants[z as usize])),
                            ErrorConstructor => (self.atom_of(constants[y as usize]), z),
                            BigIntLiteral => (self.atom_of(constants[y as usize]), z),
                            RegExpLiteral => (
                                self.atom_of(constants[y as usize]),
                                self.atom_of(constants[z as usize]),
                            ),
                            _ => (y, z),
                        };
                        self.emit(
                            &[
                                o | reg(x) << 16,
                                y as u64 | (z as u64) << 32,
                                d as u64 | (e as u64) << 32,
                            ],
                            cost,
                            suffix,
                        )
                    }
                }
            }
            assert_eq!(self.code.len(), starts[i] + plan.total);
            if options.fuse {
                self.fuse(code, plan, starts[i]);
            }
        }
    }
    /// Renumbers the first word of each adjacent pair the table has a
    /// handler for. Nothing else changes: both instructions keep their
    /// words and operands, so a jump to the second, a stop between the two,
    /// the cost table, the handler ranges and the liveness maps are as they
    /// were, and the pair is found again from the same artifact.
    fn fuse(&mut self, code: &[Inst], plan: &Plan, start: usize) {
        let mut n = 0;
        while n + 1 < code.len() {
            let (a, b) = (code[n].op, code[n + 1].op);
            let adjacent =
                plan.fuel_before[n + 1] == 0 && plan.word[n + 1] == plan.word[n] + words(a) as u32;
            let pair = crate::interp::FUSED
                .iter()
                .position(|&p| p == (a as u16, b as u16));
            match pair {
                Some(k) if adjacent => {
                    let at = start + plan.word[n] as usize;
                    self.code[at] = (self.code[at] & !0xffff) | (OPS + k) as u64;
                    n += 2;
                }
                _ => n += 1,
            }
        }
    }
    fn emit(&mut self, w: &[u64], cost: u8, suffix: u16) {
        for (i, &x) in w.iter().enumerate() {
            self.code.push(x);
            self.cost.push(if i == 0 { cost } else { 0 });
            self.suffix.push(suffix);
        }
    }
}

struct Plan {
    /// For each instruction: its word offset, the address a jump to it
    /// lands on, and the fuel word placed before it, if any.
    word: Vec<u32>,
    label: Vec<u32>,
    fuel_before: Vec<u32>,
    inst_cost: Vec<u8>,
    suffix: Vec<u16>,
    block_cost: Vec<u32>,
    handlers: Vec<[u32; 5]>,
    inst_of: Vec<u32>,
    offsets: Vec<u32>,
    flow: Flow,
    fill: u32,
    total: usize,
    block_fuel: bool,
}

impl Plan {
    fn index(&self, at: u32) -> usize {
        self.offsets.binary_search(&at).expect("branch target")
    }
    fn cost_at(&self, n: usize) -> u32 {
        if self.block_fuel {
            self.block_cost.get(n).copied().unwrap_or(0)
        } else {
            0
        }
    }
    /// Whether no register from the call's receiver up is read after it.
    fn windowed(&self, code: &[Inst], n: usize) -> bool {
        let (receiver, dest) = (code[n].args[2], code[n].args[0]);
        let w = self.flow.words;
        let after = &self.flow.after[n * w..(n + 1) * w];
        (receiver as usize..w * 64)
            .all(|r| r == dest as usize || after[r / 64] >> (r % 64) & 1 == 0)
    }
    fn new(f: &exact_js_vm_api::bytecode::Function, code: &[Inst], options: Options) -> Self {
        let offsets: Vec<u32> = code.iter().map(|i| i.at).collect();
        let n = code.len();
        let index = |at: u32| offsets.binary_search(&at).expect("branch target");
        let handlers: Vec<[usize; 4]> = f
            .handlers
            .iter()
            .map(|h| {
                let end = offsets.partition_point(|&o| o < h.end);
                [
                    index(h.start),
                    end,
                    index(h.handler_pc),
                    h.catch_reg as usize,
                ]
            })
            .collect();
        let flow = liveness(code, &index, &handlers, f.reg_count);
        let fill = (0..f.reg_count)
            .rev()
            .find(|&r| flow.live_in[r as usize / 64] >> (r % 64) & 1 != 0)
            .map_or(0, |r| r + 1);
        let mut leader = vec![false; n + 1];
        leader[0] = true;
        for (i, inst) in code.iter().enumerate() {
            match inst.op {
                Op::Jump => leader[index(inst.args[0])] = true,
                Op::JumpIfFalse | Op::JumpIfTrue => leader[index(inst.args[1])] = true,
                _ => {}
            }
            if ends_block(inst.op) {
                leader[i + 1] = true;
            }
        }
        for h in &handlers {
            leader[h[2]] = true;
        }
        let mut block_cost = vec![0u32; n + 1];
        let mut suffix = vec![0u16; n];
        let mut run = 0u32;
        for i in (0..n).rev() {
            suffix[i] = run.min(65535) as u16;
            run += 1;
            if leader[i] {
                block_cost[i] = run;
                run = 0;
            }
        }
        // An elided instruction's unit is charged with the next kept one.
        let mut inst_cost = vec![1u8; n];
        if !options.keep_checks {
            let mut carry = 0u8;
            for i in 0..n {
                if elided(code[i].op) {
                    carry += 1;
                    inst_cost[i] = 0;
                } else {
                    inst_cost[i] += carry;
                    carry = 0;
                }
            }
        }
        let mut word = vec![0u32; n + 1];
        let mut label = vec![0u32; n + 1];
        let mut fuel_before = vec![0u32; n];
        let mut inst_of = vec![];
        let mut at = 0u32;
        for i in 0..n {
            let falls = i > 0 && !ends_block(code[i - 1].op);
            if options.block_fuel && leader[i] && falls {
                fuel_before[i] = block_cost[i];
                inst_of.push(i as u32);
                at += 1;
            }
            word[i] = at;
            label[i] = at;
            if !(elided(code[i].op) && !options.keep_checks) {
                for _ in 0..words(code[i].op) {
                    inst_of.push(i as u32);
                }
                at += words(code[i].op) as u32;
            }
        }
        word[n] = at;
        label[n] = at;
        let handlers = handlers
            .iter()
            .map(|h| {
                [
                    label[h[0]],
                    label[h[1]],
                    label[h[2]],
                    h[3] as u32,
                    if options.block_fuel {
                        block_cost[h[2]]
                    } else {
                        0
                    },
                ]
            })
            .collect();
        Self {
            word,
            label,
            fuel_before,
            inst_cost,
            suffix,
            block_cost,
            handlers,
            inst_of,
            offsets,
            flow,
            fill,
            total: at as usize,
            block_fuel: options.block_fuel,
        }
    }
}
