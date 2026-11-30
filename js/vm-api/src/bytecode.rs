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
//! NewFunction makes a function in one record: its window is the captures,
//! then the name and the source text, and its immediate is twice the
//! parameter count plus one if the function constructs. DefineFields defines
//! on its object, in order, the data properties its shape names, with the
//! values of its window. ArrayIterator answers the iterator its method would
//! make of an array where no program can tell the method was not called, or
//! undefined. NativeIterator answers whether IteratorStep on an iterator
//! gives what calling its `next` and reading the result would. SpreadObject
//! copies onto its first operand the own enumerable properties of its second.
//! Suspend is a generator's suspension point: its operands are the register
//! the resumption writes the received value to, the register it writes the
//! resumption's kind to (0 next, 1 return, 2 throw), the value yielded, the
//! point's index in its function, and its kind (`SUSPEND_YIELD`,
//! `SUSPEND_FORWARD`, which yields an inner iterator's result unwrapped, or
//! `SUSPEND_START`, the generator's creation, always index 0, or
//! `SUSPEND_DELEGATE`). A delegation point reads the iterator from its value
//! register, and the iterator's `next` and the value to send from its two
//! destination registers. When the iterator is one of the realm's
//! generators and `next` is the realm's own, the generator suspends there
//! and the iterator answers its caller until it completes; the resumption
//! then writes its final result and kind 0, or a return's or throw's value
//! and kind. Otherwise it writes the value to send and kind 3 and continues.
//! An async function's `SUSPEND_AWAIT` point awaits its value; its state
//! record is made there, and its index may be 0, since it has no start.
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
/// Version 8 begins a method call's frame at its receiver register, so its
/// arguments are not copied: the register file is shorter and a collection
/// reads other roots, so collections, and the fuel they are charged, come at
/// other points.
/// Version 9 is the one author modules select: version 8's instructions and
/// prices, and the negotiated collation locale.
/// Version 10 is the compiler that asks for no work nothing can observe: a
/// closure holds by value a binding nothing reassigns, so no cell is made
/// for it, and the instructions `Op::since` dates to it replace helper calls.
/// No existing instruction changes its price; a program compiled under an
/// earlier version runs the instructions its compiler emitted and holds
/// none of the new ones. Its collation state and internationalisation image
/// identity are version 8's: only the authors' version negotiates.
/// Version 11 is the compiler that simplifies registers and branches after
/// it emits a function, suspends a synchronous generator and an async
/// function at `Suspend` points, and emits the direct operations and
/// allocation forms `Op::since` dates to it. A state record holds only the
/// registers live at each point and is written in place, so a suspension
/// and a resumption are charged a unit for each live register, not for each
/// register of the frame. An eligible array loop keeps its iteration state
/// in registers, one constructor argument fits in the traced delivery, and
/// a packed pop and a small growth of an object's overflow slots may reuse
/// their backing (LLP 1189, allocation forms). Previously encoded instructions keep
/// their prices, and a program of an earlier version keeps its rules.
/// Version 12 changes only the instructions emitted by the compiler.
pub const FUEL_VERSION: u32 = 12;
/// Author modules preserve the negotiated collation locale.
pub const AUTHORING_SCHEDULE: u32 = 9;
pub const WIDE: u8 = 255;
pub const SUSPEND_YIELD: u32 = 0;
pub const SUSPEND_FORWARD: u32 = 1;
pub const SUSPEND_START: u32 = 2;
pub const SUSPEND_DELEGATE: u32 = 3;
pub const SUSPEND_AWAIT: u32 = 4;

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
/// Where the next instruction runs on successful completion. An explicit
/// call can resume from a saved frame after delivering its result.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Continuation {
    Next,
    Jump,
    Test,
    Resume,
    Exit,
}

impl Op {
    /// Describes every VM opcode, including those the compiler never emits.
    /// A new opcode requires a choice of both control flow and register effect.
    fn effects(self) -> (bool, Continuation) {
        use Op::*;
        match self {
            Jump => (false, Continuation::Jump),
            JumpIfFalse | JumpIfTrue => (false, Continuation::Test),
            Call | CallMethod | CallConstructor | CallBuiltin | CallExport | HostCall => {
                (true, Continuation::Resume)
            }
            Return | Throw => (false, Continuation::Exit),
            // A suspension point writes its first two operands when it
            // resumes, and a delegation point reads them first: every pass
            // treats them as both read and written, by name.
            Suspend => (false, Continuation::Resume),
            // A construction, a call that keeps a closure's captures in its
            // caller's registers and a private accessor may run a frame.
            Construct | CallStackClosure | PrivateGet | PrivateHas => (true, Continuation::Resume),
            PrivateSet => (false, Continuation::Resume),
            LoadConst
            | LoadInt
            | LoadUndef
            | LoadNull
            | LoadBool
            | Move
            | Add
            | Sub
            | Mul
            | Div
            | Mod
            | Neg
            | BitAnd
            | BitOr
            | BitXor
            | Shl
            | Shr
            | UShr
            | Not
            | Eq
            | StrictEq
            | Lt
            | Le
            | Gt
            | Ge
            | TypeOf
            | NewCell
            | LoadCell
            | NewClosure
            | LoadUpvalue
            | LoadGlobal
            | NewObject
            | GetProp
            | GetElem
            | DeleteProp
            | NewArray
            | ArrayLen
            | NewPromise
            | PromiseThen
            | NewArrayBuffer
            | NewUint8Array
            | TypedArrayGet
            | BufferByteLen
            | DataViewGetF64
            | NewWeakMap
            | WeakMapGet
            | NewWeakSet
            | NewWeakRef
            | WeakRefDeref
            | NewFinalizationRegistry
            | StrConcat
            | StrCharCodeAt
            | StrSlice
            | StrLen
            | ToNumber
            | HasProperty
            | DeleteElem
            | RestArgs
            | LoadClosure
            | NewClass
            | NewInstance
            | Constructor
            | ConstructorResult
            | Getter
            | InstanceOf
            | RegistrySymbol
            | IteratorStep
            | GetSuper
            | IsObject
            | TypedGlobal
            | CoreGlobal
            | ErrorConstructor
            | RegExpGlobal
            | RegExpLiteral
            | ToNumeric
            | Increment
            | Decrement
            | BitNot
            | BigIntLiteral
            | NewModuleNamespace
            | NewFunction
            | ArrayIterator
            | NativeIterator
            | ArgumentCount
            | MaterializeIterator
            | IsForwardingThunk
            | LazyArrayLen
            | ObjectFromSpread => (true, Continuation::Next),
            PushTry | PopTry | StoreCell | StoreGlobal | SetProp | SetElem | ArrayPush
            | ResolvePromise | RejectPromise | QueueMicrotask | TypedArraySet | WeakMapSet
            | WeakSetAdd | FinalizationRegister | CheckFuel | CheckBinding | ArrayHole
            | CheckImportOptions | DefineFields | SpreadObject | DefineField | PrivateField => {
                (false, Continuation::Next)
            }
            // The array is made in the register that held `undefined`: the
            // register is read and written in place (`updates`).
            EnsureArray => (false, Continuation::Next),
        }
    }

    /// How many leading register operands the instruction reads and then
    /// writes in place. Every pass keeps such a register's name: no copy is
    /// forwarded into it, what was known of it ends at the instruction, and
    /// it shares with no name live after.
    pub fn updates(self) -> usize {
        match self {
            Self::Suspend => 2,
            Self::EnsureArray => 1,
            _ => 0,
        }
    }

    /// Whether the first operand is defined on normal completion without
    /// reading its old value.
    pub fn writes_destination(self) -> bool {
        self.effects().0
    }

    pub fn continuation(self) -> Continuation {
        self.effects().1
    }

    /// The first fuel schedule whose programs may hold this instruction; zero
    /// for those every admitted schedule holds.
    pub fn since(self) -> u32 {
        match self {
            Self::NewFunction
            | Self::DefineFields
            | Self::ArrayIterator
            | Self::NativeIterator
            | Self::SpreadObject => 10,
            Self::Suspend
            | Self::ArgumentCount
            | Self::Construct
            | Self::DefineField
            | Self::PrivateField
            | Self::PrivateGet
            | Self::PrivateSet
            | Self::PrivateHas
            | Self::MaterializeIterator
            | Self::IsForwardingThunk
            | Self::CallStackClosure
            | Self::LazyArrayLen
            | Self::EnsureArray
            | Self::ObjectFromSpread => 11,
            _ => 0,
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
    NewFunction(Reg,Func,Span,Count,Imm), DefineFields(Reg,Shape,Span,Count),
    ArrayIterator(Reg,Reg,Reg), NativeIterator(Reg,Reg,Reg), SpreadObject(Reg,Reg),
    Suspend(Reg,Reg,Reg,Imm,Imm),
    ArgumentCount(Reg), Construct(Reg,Reg,Reg,Span,Count),
    DefineField(Reg,Reg,Reg), PrivateField(Reg,Reg,Reg),
    PrivateGet(Reg,Reg,Reg), PrivateSet(Reg,Reg,Reg), PrivateHas(Reg,Reg,Reg),
    MaterializeIterator(Reg,Reg,Reg,Reg),
    IsForwardingThunk(Reg,Reg), CallStackClosure(Reg,Reg,Func,Span,Count),
    LazyArrayLen(Reg,Reg), EnsureArray(Reg), ObjectFromSpread(Reg,Reg,Shape,Span,Count),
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
    fuel_schedule: u32,
    pub required_units: u32,
    pub globals: u32,
    pub constants: Vec<Constant>,
    pub shapes: Vec<Vec<u32>>,
    pub functions: Vec<Function>,
}
impl BytecodeArtifact {
    /// Assembled words retain the tariff of schedule 11. Only the compiler
    /// selects the schedule that changes how those words are chosen.
    pub fn new(functions: Vec<Function>) -> Self {
        Self {
            fuel_schedule: 11,
            required_units: BuiltinUnit::Core as u32,
            globals: 0,
            constants: vec![],
            shapes: vec![vec![]],
            functions,
        }
    }
    pub fn compiled() -> Self {
        Self {
            fuel_schedule: FUEL_VERSION,
            ..Self::new(Vec::new())
        }
    }
    pub fn fuel_schedule(&self) -> u32 {
        self.fuel_schedule
    }
    pub fn encode(&self) -> Vec<u8> {
        self.encode_schedule(self.fuel_schedule)
    }
    pub fn encode_for_authoring(&self) -> Vec<u8> {
        self.encode_schedule(AUTHORING_SCHEDULE)
    }
    fn encode_schedule(&self, schedule: u32) -> Vec<u8> {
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
            schedule,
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_wide_operand_is_not_truncated() {
        let mut f = Function::new("", 300);
        f.emit(Op::Move, &[256, 2]);
        assert_eq!(f.code, [WIDE, Op::Move as u8, 0, 1, 0, 0, 2, 0, 0, 0]);
    }
}
