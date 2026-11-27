//! Executable words are derived from verified instructions. The wire format
//! and instruction indices stay the same, including in stack traces.
use crate::{
    V,
    verify::{Instruction, Literal},
};
use exact_js_vm_api::bytecode::Op;

macro_rules! opcode {
    ($($op:ident => $id:ident),+) => {$(const $id: u8 = Op::$op as u8;)+};
}
opcode! {
    LoadConst => LOAD_CONST, LoadInt => LOAD_INT, LoadUndef => LOAD_UNDEF,
    LoadNull => LOAD_NULL, LoadBool => LOAD_BOOL, LoadGlobal => LOAD_GLOBAL,
    Move => MOVE, CheckBinding => CHECK_BINDING, CheckFuel => CHECK_FUEL,
    Jump => JUMP, JumpIfTrue => JUMP_IF_TRUE, JumpIfFalse => JUMP_IF_FALSE,
    ToNumber => TO_NUMBER, Add => ADD, Sub => SUB, Mul => MUL, Div => DIV,
    Mod => MOD, Lt => LT, Le => LE, Gt => GT, Ge => GE
}
const WIDE: u8 = u8::MAX;

#[derive(Clone, Copy)]
pub(super) struct Word(u64);
impl Word {
    pub(super) fn pack(inst: Instruction, wide: &mut Vec<Instruction>) -> Self {
        let [a, b, c, d, e] = inst.args;
        if (a | b | c) <= u16::MAX.into() && d <= u8::MAX.into() && e == 0 {
            Self(
                u64::from(inst.op as u8)
                    | u64::from(a) << 8
                    | u64::from(b) << 24
                    | u64::from(c) << 40
                    | u64::from(d) << 56,
            )
        } else {
            let index = wide.len() as u64;
            wide.push(inst);
            Self(index << 8 | u64::from(WIDE))
        }
    }

    pub(super) fn unpack(self, wide: &[Instruction]) -> Instruction {
        if self.0 as u8 == WIDE {
            return wide[(self.0 >> 8) as usize];
        }
        Instruction {
            op: Op::decode(self.0 as u8).unwrap(),
            args: [
                self.a() as u32,
                self.b() as u32,
                self.c() as u32,
                (self.0 >> 56) as u32,
                0,
            ],
        }
    }

    fn a(self) -> usize {
        (self.0 >> 8) as u16 as usize
    }
    fn b(self) -> usize {
        (self.0 >> 24) as u16 as usize
    }
    fn c(self) -> usize {
        (self.0 >> 40) as u16 as usize
    }

    #[inline(always)]
    pub(super) fn step(
        self,
        regs: &mut [V],
        globals: &[V],
        constants: &[Literal],
        pc: &mut u32,
    ) -> bool {
        let a = self.a();
        let b = self.b();
        let opcode = self.0 as u8;
        macro_rules! numeric {
            ($op:ident) => {{
                let (Some(x), Some(y)) = (regs[b].as_number(), regs[self.c()].as_number()) else {
                    return false;
                };
                number_binary(Op::$op, x, y)
            }};
        }
        let v = match opcode {
            LOAD_INT => V::int(b as i32),
            LOAD_UNDEF => V::UNDEFINED,
            LOAD_NULL => V::NULL,
            LOAD_BOOL => V::bool(b != 0),
            LOAD_GLOBAL => globals[b],
            LOAD_CONST => {
                let Literal::Word(word) = constants[b] else {
                    return false;
                };
                word
            }
            MOVE => regs[b],
            CHECK_BINDING => return regs[a] != globals[b],
            CHECK_FUEL => return true,
            JUMP => {
                *pc = a as u32;
                return true;
            }
            JUMP_IF_FALSE | JUMP_IF_TRUE => {
                let Some(test) = regs[a].as_bool() else {
                    return false;
                };
                if test == (opcode == JUMP_IF_TRUE) {
                    *pc = b as u32;
                }
                return true;
            }
            TO_NUMBER => {
                let Some(n) = regs[b].as_number() else {
                    return false;
                };
                V::number(n)
            }
            ADD => numeric!(Add),
            SUB => numeric!(Sub),
            MUL => numeric!(Mul),
            DIV => numeric!(Div),
            MOD => numeric!(Mod),
            LT => numeric!(Lt),
            LE => numeric!(Le),
            GT => numeric!(Gt),
            GE => numeric!(Ge),
            _ => return false,
        };
        regs[a] = v;
        true
    }
}

#[inline]
pub(super) fn number_binary(op: Op, x: f64, y: f64) -> V {
    match op {
        Op::Add => V::number(x + y),
        Op::Sub => V::number(x - y),
        Op::Mul => V::number(x * y),
        Op::Div => V::number(x / y),
        Op::Mod => V::number(x % y),
        Op::Lt => V::bool(x < y),
        Op::Le => V::bool(x <= y),
        Op::Gt => V::bool(x > y),
        Op::Ge => V::bool(x >= y),
        _ => unreachable!(),
    }
}
