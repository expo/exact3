use crate::{dispatch::Word, reduction::Reduction, string::Index, wire::*, V};
use exact_js_vm_api::{bytecode::*, BuiltinUnit, Refusal};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

pub(crate) const LINKED: u32 = BuiltinUnit::Core as u32
    | BuiltinUnit::TypedArrays as u32
    | BuiltinUnit::WeakRef as u32
    | BuiltinUnit::RegExp as u32
    | BuiltinUnit::RegExpProperties as u32
    | BuiltinUnit::Proxy as u32
    | exact_js_vm_api::platform::AUTHOR_UNITS;
const SUPPORTED: u32 =
    LINKED | BuiltinUnit::BigInt as u32 | BuiltinUnit::Normalize as u32 | BuiltinUnit::Intl as u32;
/// The oldest fuel schedule a program is admitted under outside a
/// checkpoint. A program compiled for schedule 7 loads and runs with that
/// schedule's answers and prices; its calls all copy.
const PROGRAM_SCHEDULES: u32 = 7;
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
    /// This function's row in the feedback table: its index among the
    /// functions with sites, or `u32::MAX` if it has none.
    pub site_row: u32,
    pub registers: u32,
    pub frame_fuel: u64,
    /// Smallest register index `<= registers` such that every register in
    /// `skip_zero_from..registers` is unconditionally written by pure linear
    /// instructions in `code[0..def_prefix_len]` before any read, branch,
    /// allocation, collection, throw, or span exit.
    pub skip_zero_from: u32,
    pub def_prefix_len: u32,
    pub preserve_args: bool,
    /// Whether its windowed calls may begin their callee's window at the
    /// receiver: it keeps no original arguments past its window, and each
    /// such call is proven to leave dead the registers the window covers.
    pub windows: bool,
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
    pub host_entries: BTreeMap<u32, crate::host_shapes::Signature>,
    pub feedback_sites: usize,
    pub units: u32,
    pub uses_date: bool,
    pub wire: Vec<u8>,
    pub constants: Vec<Literal>,
    /// For each constant naming a compiler helper (`\0` and a global
    /// operation's name), that operation's value, resolved once at load.
    pub helpers: Vec<Option<V>>,
    pub shapes: Vec<Vec<u32>>,
    pub functions: Vec<Body>,
    pub exports: BTreeMap<String, u32>,
    pub globals: u32,
    pub wire_globals: u32,
    pub fuel_version: u32,
}
impl Program {
    pub(super) fn legacy_slots(&self) -> Option<u32> {
        (self.globals != self.wire_globals).then(|| self.wire_globals.max(5))
    }
}
#[derive(Clone)]
pub struct VerifiedBytecode(pub(crate) Rc<Program>);

impl VerifiedBytecode {
    pub fn required_units(&self) -> u32 {
        self.0.units
    }
}
pub fn verify_bytecode(bytes: &[u8]) -> Checked<VerifiedBytecode> {
    verify_with_units(bytes, LINKED)
}
pub fn verify_with_units(bytes: &[u8], linked: u32) -> Checked<VerifiedBytecode> {
    verify(bytes, linked, false)
}
pub(super) fn verify_checkpoint_bytecode(bytes: &[u8], linked: u32) -> Checked<VerifiedBytecode> {
    verify(bytes, linked, true)
}
fn verify(bytes: &[u8], linked: u32, checkpoint: bool) -> Checked<VerifiedBytecode> {
    use Operand::*;
    let mut r = Reader(bytes);
    require(r.take(4)? == MAGIC, "bytecode magic")?;
    require(r.word()? == VERSION, "bytecode version")?;
    let fuel_version = r.word()?;
    require(
        (PROGRAM_SCHEDULES..=FUEL_VERSION).contains(&fuel_version)
            || (checkpoint && (3..FUEL_VERSION).contains(&fuel_version)),
        "fuel table version",
    )?;
    let units = r.word()?;
    require(
        units & BuiltinUnit::RegExpProperties as u32 == 0
            || units & BuiltinUnit::RegExp as u32 != 0,
        "Unicode properties require RegExp",
    )?;
    let missing = units & !(linked & SUPPORTED);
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
            BuiltinUnit::RegExpProperties,
            BuiltinUnit::Console,
            BuiltinUnit::Fetch,
            BuiltinUnit::Url,
            BuiltinUnit::TextEncoding,
            BuiltinUnit::Timers,
            BuiltinUnit::WebSocket,
            BuiltinUnit::Intervals,
            BuiltinUnit::Base64,
            BuiltinUnit::Abort,
            BuiltinUnit::Crypto,
            BuiltinUnit::Request,
            BuiltinUnit::Performance,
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
    let mut decoded = Vec::new();
    // Any string constant naming `Date` can reach it: a property read, a
    // destructuring key, or a computed member such as `globalThis['Date']`.
    let uses_date = constants
        .iter()
        .any(|c| matches!(c, Literal::String(name) if name == b"Date"));
    let mut exports = BTreeMap::new();
    let mut reserved_store = false;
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
            require(
                op.since() <= fuel_version,
                "instruction is newer than the fuel schedule",
            )?;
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
                Op::RegExpGlobal | Op::RegExpLiteral => BuiltinUnit::RegExp,
                Op::BigIntLiteral => BuiltinUnit::BigInt,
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
            reserved_store |= op == Op::StoreGlobal && (2..=4).contains(&args[0]);
            if op == Op::DefineFields {
                // A run is at most the 64 fields a shape names, so it is
                // one batch of work.
                require(
                    shapes[args[1] as usize].len() == args[3] as usize && args[3] <= 64,
                    "one value for each of at most 64 fields",
                )?;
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
        decoded.push((sites, registers, captures, code, handlers));
    }
    let host_entries = crate::host_shapes::read(&mut r)?;
    r.end()?;
    if !host_entries.is_empty() {
        let mut seen = BTreeSet::new();
        for (_, _, _, code, _) in &decoded {
            for inst in code
                .iter()
                .filter(|i| matches!(i.op, Op::HostCall | Op::CallBuiltin))
            {
                if let Some(entry) = host_entries.get(&inst.args[1]) {
                    require(
                        entry.parameters.len() == inst.args[3] as usize
                            && entry.asynchronous == (inst.op == Op::HostCall),
                        "host entry signature differs from instruction",
                    )?;
                    seen.insert(inst.args[1]);
                }
            }
        }
        require(
            seen.len() == host_entries.len(),
            "unused host entry signature",
        )?;
    }
    let legacy = reserved_store && !exports.contains_key("__init__");
    require(
        !legacy || checkpoint,
        "reserved global write requires a module initializer",
    )?;
    let wire_globals = globals;
    // An older checkpoint used slots 2 to 4 as scratch globals. Every global
    // operand of every form moves to its own slot before any word is packed
    // or any reduction captures one.
    let globals = if legacy {
        let start = globals.max(5);
        let relocated = start
            .checked_add(3)
            .ok_or_else(|| invalid("relocated global count"))?;
        for (_, _, _, code, _) in &mut decoded {
            for inst in code.iter_mut() {
                for (i, kind) in inst.op.operands().iter().enumerate() {
                    if *kind == Global && (2..=4).contains(&inst.args[i]) {
                        inst.args[i] = start + inst.args[i] - 2;
                    }
                }
            }
        }
        relocated
    } else {
        globals
    };
    let mut rows = 0;
    for (sites, registers, captures, code, handlers) in decoded {
        let site_row = if sites == 0 {
            u32::MAX
        } else {
            rows += 1;
            rows - 1
        };
        let preserve_args = code
            .iter()
            .any(|i| matches!(i.op, Op::RestArgs | Op::CallExport));
        let windows = !preserve_args
            && fuel_version >= 8
            && crate::liveness::windows_proven(&code, &handlers, registers);
        let mut wide = Vec::new();
        let mut words: Vec<_> = code
            .iter()
            .copied()
            .map(|inst| Word::pack(inst, &mut wide))
            .collect();
        let reductions = Reduction::lower(&code, &mut words);
        Word::set_spans(&mut words);
        let (skip_zero_from, def_prefix_len) =
            write_before_read_prefix(&code, &words, &constants, registers);
        functions.push(Body {
            sites,
            site_row,
            preserve_args,
            windows,
            registers,
            frame_fuel: (registers / 4096) as u64,
            skip_zero_from,
            def_prefix_len,
            captures,
            code: words,
            wide,
            reductions,
            handlers,
        })
    }
    for body in &functions {
        for word in &body.code {
            let inst = body.unpack(*word);
            if inst.op == Op::NewClosure {
                require(
                    inst.args[3] == functions[inst.args[1] as usize].captures,
                    "closure capture count",
                )?
            }
            // A function's window is its captures, then its name and source;
            // its length is an index.
            if inst.op == Op::NewFunction {
                require(
                    inst.args[3].checked_sub(2) == Some(functions[inst.args[1] as usize].captures)
                        && inst.args[4] >> 1 <= i32::MAX as u32,
                    "function capture count",
                )?
            }
        }
    }
    let feedback_sites = functions
        .iter()
        .try_fold(0usize, |n, f| n.checked_add(f.sites as usize))
        .ok_or_else(|| invalid("feedback site count"))?;
    let helpers = constants
        .iter()
        .map(|c| match c {
            Literal::String(name) if name.starts_with(b"\0") => V::builtin("global", name),
            _ => None,
        })
        .collect();
    Ok(VerifiedBytecode(Rc::new(Program {
        host_entries,
        feedback_sites,
        units,
        uses_date,
        wire: bytes.to_vec(),
        helpers,
        constants,
        shapes,
        functions,
        exports,
        globals,
        wire_globals,
        fuel_version,
    })))
}

/// Forward write-before-read prefix analysis for a verified function body.
/// Returns `(skip_zero_from, def_prefix_len)` where every register in
/// `skip_zero_from..registers` is unconditionally defined within
/// `code[0..def_prefix_len]` by pure linear instructions that cannot allocate,
/// collect, throw, branch, or leave the first span.
fn write_before_read_prefix(
    code: &[Instruction],
    words: &[Word],
    constants: &[Literal],
    registers: u32,
) -> (u32, u32) {
    let regs = registers as usize;
    if regs == 0 || regs > 1024 || words.is_empty() || words[0].reduction_index().is_some() {
        return (registers, 0);
    }
    let limit = (words[0].span() as usize).min(code.len()).min(32);
    let mut defined = vec![false; regs];
    let mut read_first = vec![false; regs];
    let mut def_at = vec![0usize; regs];
    for pc in 0..limit {
        let w = words[pc];
        if w.opcode() == crate::dispatch::WIDE || w.reduction_index().is_some() {
            break;
        }
        let inst = code[pc];
        let [a, b, ..] = inst.args;
        match inst.op {
            Op::LoadInt
            | Op::LoadUndef
            | Op::LoadNull
            | Op::LoadBool
            | Op::LoadClosure
            | Op::LoadGlobal
            | Op::LoadUpvalue => {
                let dst = a as usize;
                if !defined[dst] {
                    defined[dst] = true;
                    def_at[dst] = pc + 1;
                }
            }
            Op::LoadConst => {
                if !matches!(constants[b as usize], Literal::Word(_)) {
                    break;
                }
                let dst = a as usize;
                if !defined[dst] {
                    defined[dst] = true;
                    def_at[dst] = pc + 1;
                }
            }
            Op::Move | Op::IsObject => {
                let src = b as usize;
                if !defined[src] {
                    read_first[src] = true;
                }
                let dst = a as usize;
                if !defined[dst] {
                    defined[dst] = true;
                    def_at[dst] = pc + 1;
                }
            }
            Op::CheckFuel => {}
            _ => break,
        }
    }
    let mut skip_from = regs;
    let mut last_def_pc = 0usize;
    while skip_from > 0 && defined[skip_from - 1] && !read_first[skip_from - 1] {
        skip_from -= 1;
        last_def_pc = last_def_pc.max(def_at[skip_from]);
    }
    if skip_from == regs {
        (registers, 0)
    } else {
        debug_assert!((last_def_pc as u64) <= words[0].span());
        (skip_from as u32, last_def_pc as u32)
    }
}
