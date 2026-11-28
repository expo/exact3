use crate::{Key, Shape, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op {
    Halt,
    Const,
    Move,
    Add,
    Sub,
    Less,
    Jump,
    JumpFalse,
    NewObject,
    NewArray,
    GetProp,
    SetProp,
    GetElem,
    SetElem,
    Closure,
    Call,
    Return,
    New,
    Generator,
    Next,
    Yield,
    IterResult,
    SetPrototype,
    Native,
    Loop,
}

impl Op {
    pub fn decode(byte: u8) -> Option<Self> {
        Some(match byte {
            0 => Self::Halt,
            1 => Self::Const,
            2 => Self::Move,
            3 => Self::Add,
            4 => Self::Sub,
            5 => Self::Less,
            6 => Self::Jump,
            7 => Self::JumpFalse,
            8 => Self::NewObject,
            9 => Self::NewArray,
            10 => Self::GetProp,
            11 => Self::SetProp,
            12 => Self::GetElem,
            13 => Self::SetElem,
            14 => Self::Closure,
            15 => Self::Call,
            16 => Self::Return,
            17 => Self::New,
            18 => Self::Generator,
            19 => Self::Next,
            20 => Self::Yield,
            21 => Self::IterResult,
            22 => Self::SetPrototype,
            23 => Self::Native,
            24 => Self::Loop,
            _ => return None,
        })
    }
}

/// One fixed-width decoded instruction. `imm` is a constant, key, shape, site,
/// function, array length, or signed jump according to the opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Instr {
    pub op: u8,
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub imm: i32,
}

impl Instr {
    pub const fn new(op: Op, a: u8, b: u8, c: u8, imm: i32) -> Self {
        Self {
            op: op as u8,
            a,
            b,
            c,
            imm,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub entry: u32,
    pub registers: u16,
    pub parameters: u8,
    pub generator: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub code: Vec<Instr>,
    pub constants: Vec<Value>,
    pub keys: Vec<Key>,
    pub shapes: Vec<Shape>,
    pub functions: Vec<Function>,
    pub entry: u32,
    pub registers: u16,
    pub cache_sites: u16,
}

impl Program {
    pub fn verify(&self) -> Result<(), &'static str> {
        if self.entry as usize >= self.code.len() || self.registers == 0 {
            return Err("entry");
        }
        for function in &self.functions {
            if function.entry as usize >= self.code.len()
                || function.registers == 0
                || u16::from(function.parameters) > function.registers
            {
                return Err("function");
            }
        }
        for (pc, ins) in self.code.iter().enumerate() {
            let op = Op::decode(ins.op).ok_or("opcode")?;
            let limit = self
                .functions
                .iter()
                .enumerate()
                .filter(|(_, function)| function.entry as usize <= pc)
                .max_by_key(|(_, function)| function.entry)
                .map_or(self.registers, |(_, function)| function.registers);
            let register = |index: u8| (u16::from(index) < limit).then_some(()).ok_or("register");
            let range = |start: u8, count: u8| {
                (u16::from(start) + u16::from(count) <= limit)
                    .then_some(())
                    .ok_or("register")
            };
            match op {
                Op::Halt | Op::Const | Op::JumpFalse | Op::Return | Op::Yield | Op::Native => {
                    register(ins.a)?
                }
                Op::Move | Op::GetProp | Op::SetProp | Op::Next | Op::SetPrototype => {
                    register(ins.a)?;
                    register(ins.b)?;
                }
                Op::Add
                | Op::Sub
                | Op::Less
                | Op::GetElem
                | Op::SetElem
                | Op::IterResult
                | Op::Loop => {
                    register(ins.a)?;
                    register(ins.b)?;
                    register(ins.c)?;
                }
                Op::NewObject | Op::NewArray | Op::Closure | Op::Generator => {
                    register(ins.a)?;
                    range(ins.b, ins.c)?;
                }
                Op::Call | Op::New => {
                    register(ins.a)?;
                    range(ins.b, ins.c.saturating_add(1))?;
                }
                Op::Jump => {}
            }
            let target = pc as isize + ins.imm as isize;
            if matches!(op, Op::Jump | Op::JumpFalse | Op::Loop)
                && !(0..self.code.len() as isize).contains(&target)
            {
                return Err("jump");
            }
            let table = match op {
                Op::Const => Some((ins.imm, self.constants.len())),
                Op::NewObject => Some((ins.imm, self.shapes.len())),
                Op::GetProp | Op::SetProp => Some((i32::from(ins.c), self.keys.len())),
                Op::Closure | Op::Generator => Some((ins.imm, self.functions.len())),
                _ => None,
            };
            if table.is_some_and(|(index, len)| !(0..len as i32).contains(&index)) {
                return Err("table index");
            }
        }
        Ok(())
    }
}
