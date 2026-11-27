use crate::{dispatch::Word, reduction::Reduction, string::Index, wire::*, V};
use exact_js_vm_api::{bytecode::*, BuiltinUnit, Refusal};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

pub(crate) const LINKED: u32 =
    BuiltinUnit::Core as u32 | BuiltinUnit::TypedArrays as u32 | BuiltinUnit::WeakRef as u32;
#[derive(Clone, Copy)]
pub(crate) struct Instruction {
    pub op: Op,
    pub args: [u32; 5],
}
pub(super) enum Literal {
    Word(V),
    String(Vec<u8>),
}
pub(crate) struct Body {
    pub sites: u32,
    pub registers: u32,
    pub preserve_args: bool,
    pub captures: u32,
    pub code: Vec<Word>,
    pub wide: Vec<Instruction>,
    pub reductions: Vec<Reduction>,
    pub handlers: Vec<HandlerRange>,
}
impl Body {
    pub(super) fn unpack(&self, word: Word) -> Instruction {
        let scalar = word
            .reduction_index()
            .map_or(word, |index| self.reductions[index].original);
        scalar.unpack(&self.wide)
    }
}
pub(crate) struct Program {
    pub feedback_sites: usize,
    pub units: u32,
    pub wire: Vec<u8>,
    pub constants: Vec<Literal>,
    pub shapes: Vec<Vec<u32>>,
    pub functions: Vec<Body>,
    pub exports: BTreeMap<String, u32>,
    pub globals: u32,
}
#[derive(Clone)]
pub struct VerifiedBytecode(pub(crate) Rc<Program>);

pub fn verify_bytecode(bytes: &[u8]) -> Checked<VerifiedBytecode> {
    verify_with_units(bytes, LINKED)
}
pub fn verify_with_units(bytes: &[u8], linked: u32) -> Checked<VerifiedBytecode> {
    use Operand::*;
    let mut r = Reader(bytes);
    require(r.take(4)? == MAGIC, "bytecode magic")?;
    require(r.word()? == VERSION, "bytecode version")?;
    require(r.word()? == FUEL_VERSION, "fuel table version")?;
    let units = r.word()?;
    let missing = units & !(linked & LINKED);
    if missing != 0 {
        let names = [
            BuiltinUnit::Core,
            BuiltinUnit::RegExp,
            BuiltinUnit::TypedArrays,
            BuiltinUnit::Proxy,
            BuiltinUnit::Intl,
            BuiltinUnit::BigInt,
            BuiltinUnit::WeakRef,
            BuiltinUnit::Normalize,
            BuiltinUnit::StructuredClone,
        ];
        let names = names
            .iter()
            .filter(|u| missing & **u as u32 != 0)
            .collect::<Vec<_>>();
        return Err(Refusal::new(
            "MissingBuiltin",
            format!("install units {names:?} (mask {missing:#x})"),
        ));
    }
    let globals = r.word()?;
    require(globals <= 65535, "global count")?;
    let mut constants = Vec::new();
    for _ in 0..r.word()? {
        constants.push(match r.byte()? {
            0 => {
                let bits = r.long()?;
                let n = f64::from_bits(bits);
                require(
                    crate::JsValue::number(n).bits() == bits,
                    "noncanonical numeric constant",
                )?;
                Literal::Word(V::number(n))
            }
            1 => {
                let b = r.blob()?;
                Index::measure(b)?;
                Literal::String(b.to_vec())
            }
            _ => return Err(invalid("constant tag")),
        });
    }
    // Multiple constants may name the same property. Feedback at every
    // site uses the first pool index for that spelling.
    let mut first = BTreeMap::new();
    let atoms = constants
        .iter()
        .enumerate()
        .map(|(i, c)| match c {
            Literal::String(s) => *first.entry(s.as_slice()).or_insert(i as u32),
            Literal::Word(_) => 0,
        })
        .collect::<Vec<_>>();
    let key = |k: u32| matches!(constants.get(k as usize), Some(Literal::String(_)));
    let mut shapes = Vec::new();
    for _ in 0..r.word()? {
        let mut keys = Vec::new();
        let mut seen = BTreeSet::new();
        for _ in 0..r.word()? {
            let k = r.word()?;
            require(key(k), "shape property key")?;
            let Literal::String(name) = &constants[k as usize] else {
                unreachable!()
            };
            require(seen.insert(name), "duplicate shape field")?;
            keys.push(k)
        }
        shapes.push(keys)
    }
    let mut functions = Vec::new();
    let mut exports = BTreeMap::new();
    let count = r.word()?;
    for fi in 0..count {
        let name = r.text()?;
        let registers = r.word()?;
        let captures = r.word()?;
        let sites = r.word()?;
        require(
            (1..=65535).contains(&registers) && captures <= 65535,
            "register or capture count",
        )?;
        if !name.is_empty() {
            require(
                captures == 0 && exports.insert(name, fi).is_none(),
                "invalid export",
            )?
        }
        let mut handlers = Vec::new();
        for _ in 0..r.word()? {
            handlers.push(HandlerRange {
                start: r.word()?,
                end: r.word()?,
                handler_pc: r.word()?,
                catch_reg: r.word()?,
            })
        }
        let raw = r.blob()?;
        require(sites as usize <= raw.len(), "feedback vector length")?;
        require(raw.len() <= u32::MAX as usize, "function body length")?;
        let mut stream = Reader(raw);
        let mut code = Vec::new();
        let mut offsets = BTreeMap::new();
        while !stream.0.is_empty() {
            offsets.insert((raw.len() - stream.0.len()) as u32, code.len() as u32);
            let first = stream.byte()?;
            let wide = first == WIDE;
            let op = Op::decode(if wide { stream.byte()? } else { first })
                .ok_or_else(|| invalid("unknown opcode"))?;
            let required = match op {
                Op::TypedGlobal
                | Op::NewArrayBuffer
                | Op::NewUint8Array
                | Op::TypedArrayGet
                | Op::TypedArraySet
                | Op::BufferByteLen
                | Op::DataViewGetF64 => BuiltinUnit::TypedArrays,
                Op::NewWeakRef
                | Op::WeakRefDeref
                | Op::NewFinalizationRegistry
                | Op::FinalizationRegister => BuiltinUnit::WeakRef,
                _ => BuiltinUnit::Core,
            };
            require(
                units & required as u32 != 0,
                "instruction requires undeclared unit",
            )?;
            let mut args = [0; 5];
            for (i, &operand) in op.operands().iter().enumerate() {
                let a = if wide {
                    stream.word()?
                } else {
                    stream.byte()? as u32
                };
                require(
                    match operand {
                        Reg => a < registers,
                        Span => a <= registers,
                        Count => {
                            i > 0
                                && registers
                                    .checked_sub(args[i - 1])
                                    .is_some_and(|rem| a <= rem)
                        }
                        Const => (a as usize) < constants.len(),
                        Key => key(a),
                        Func => a < count,
                        Site => a < sites,
                        Bool => a < 2,
                        Global => a < globals,
                        Upvalue => a < captures,
                        Handler => (a as usize) < handlers.len(),
                        Shape => (a as usize) < shapes.len(),
                        Target | Imm => true,
                    },
                    "invalid instruction operand",
                )?;
                args[i] = if matches!(operand, Key) {
                    atoms[a as usize]
                } else {
                    a
                };
            }
            if matches!(op, Op::CoreGlobal | Op::ErrorConstructor) {
                let Literal::String(name) = &constants[args[1] as usize] else {
                    return Err(invalid("builtin key"));
                };
                require(
                    crate::JsValue::builtin(
                        if op == Op::CoreGlobal {
                            "global"
                        } else {
                            "errors"
                        },
                        name,
                    )
                    .is_some(),
                    "unknown core global",
                )?;
            }
            code.push(Instruction { op, args })
        }
        require(
            matches!(
                code.last().map(|i| i.op),
                Some(Op::Return | Op::Throw | Op::Jump)
            ),
            "function falls through",
        )?;
        let boundary = |n: &u32| {
            offsets
                .get(n)
                .copied()
                .ok_or_else(|| invalid("target is not an instruction boundary"))
        };
        for inst in &mut code {
            for (i, kind) in inst.op.operands().iter().enumerate() {
                if *kind == Target {
                    inst.args[i] = boundary(&inst.args[i])?
                }
            }
        }
        for h in &mut handlers {
            h.start = boundary(&h.start)?;
            h.end = if h.end as usize == raw.len() {
                code.len() as u32
            } else {
                boundary(&h.end)?
            };
            h.handler_pc = boundary(&h.handler_pc)?;
            require(
                h.start < h.end
                    && h.catch_reg < registers
                    && !(h.start..h.end).contains(&h.handler_pc),
                "invalid exception range",
            )?;
        }
        // Handler numbers refer to table order. Check nesting using a sorted view.
        let mut ranges = handlers
            .iter()
            .map(|h| (h.start, std::cmp::Reverse(h.end)))
            .collect::<Vec<_>>();
        ranges.sort_unstable();
        let mut stack = Vec::new();
        for (start, std::cmp::Reverse(end)) in ranges {
            while stack.last().is_some_and(|&(_, e)| start >= e) {
                stack.pop();
            }
            require(
                stack
                    .last()
                    .is_none_or(|&(s, e)| end <= e && (start, end) != (s, e)),
                "crossing exception ranges",
            )?;
            stack.push((start, end));
        }
        let preserve_args = code
            .iter()
            .any(|i| matches!(i.op, Op::RestArgs | Op::CallExport));
        let mut wide = Vec::new();
        let mut words: Vec<_> = code
            .iter()
            .copied()
            .map(|inst| Word::pack(inst, &mut wide))
            .collect();
        let reductions = Reduction::lower(&code, &mut words);
        Word::set_spans(&mut words);
        functions.push(Body {
            sites,
            preserve_args,
            registers,
            captures,
            code: words,
            wide,
            reductions,
            handlers,
        })
    }
    r.end()?;
    for body in &functions {
        for word in &body.code {
            let inst = body.unpack(*word);
            if inst.op == Op::NewClosure {
                require(
                    inst.args[3] == functions[inst.args[1] as usize].captures,
                    "closure capture count",
                )?
            }
        }
    }
    let feedback_sites = functions
        .iter()
        .try_fold(0usize, |n, f| n.checked_add(f.sites as usize))
        .ok_or_else(|| invalid("feedback site count"))?;
    Ok(VerifiedBytecode(Rc::new(Program {
        feedback_sites,
        units,
        wire: bytes.to_vec(),
        constants,
        shapes,
        functions,
        exports,
        globals,
    })))
}
