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
/// Version 8 runs the closed-world bake-time optimizer over the bundle's
/// bytecode, making fuel a declared function of the optimised program.
pub const FUEL_VERSION: u32 = 8;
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
    CallDirect(Reg,Func,Reg,Span,Count),
    CallClosure(Reg,Reg,Reg,Span,Count),
    LoadClosureUpvalue(Reg,Reg,Imm),
    GuardFunc(Reg,Func,Target),
    TypeOfIs(Reg,Reg,Imm),
    FastCheck(Reg,Reg,Imm),
    NewObjectInit(Reg,Shape,Span,Count),
    NewClassInst(Reg,Reg,Shape,Span,Count),
    NewClassInstSym(Reg,Reg,Shape,Span,Count),
    JumpIfStrictEq(Reg,Reg,Target),
    JumpIfNotStrictEq(Reg,Reg,Target),
    GuardShape(Reg,Site,Target),
    GetSlot(Reg,Reg,Key,Site),
    SetSlot(Reg,Key,Reg,Site),
    GuardPackedArray(Reg,Target),

}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionMeta {
    pub name: u32,
    pub source: u32,
    pub length: u32,
    pub constructable: bool,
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
    pub meta: Option<FunctionMeta>,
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
            meta: None,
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
        let meta_count = self.functions.iter().filter(|f| f.meta.is_some()).count() as u32;
        if meta_count > 0 {
            word(&mut out, meta_count);
            for (fi, f) in self.functions.iter().enumerate() {
                if let Some(m) = f.meta {
                    word(&mut out, fi as u32);
                    word(&mut out, m.name);
                    word(&mut out, m.source);
                    word(&mut out, m.length);
                    out.push(u8::from(m.constructable));
                }
            }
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
