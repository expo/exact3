//! Executable words are derived from verified instructions. The wire format
//! and instruction indices stay the same, including in stack traces.
use crate::{
    verify::{Instruction, Literal},
    V,
};
use exact_js_vm_api::bytecode::Op;

macro_rules! opcode {
    ($($linear:ident => $linear_id:ident),+; $($end:ident => $end_id:ident),+) => {
        $(const $linear_id: u8 = Op::$linear as u8;)+
        $(const $end_id: u8 = Op::$end as u8;)+
        /// One load per instruction, whatever the opcodes' values.
        const LINEAR: [bool; 256] = {
            let mut table = [false; 256];
            $(table[$linear_id as usize] = true;)+
            table
        };
        #[inline(always)]
        fn linear(opcode: u8) -> bool {
            LINEAR[opcode as usize]
        }
    };
}
opcode! {
    LoadConst => LOAD_CONST, LoadInt => LOAD_INT, LoadUndef => LOAD_UNDEF,
    LoadNull => LOAD_NULL, LoadBool => LOAD_BOOL, LoadGlobal => LOAD_GLOBAL,
    Move => MOVE, CheckBinding => CHECK_BINDING, CheckFuel => CHECK_FUEL,
    ToNumber => TO_NUMBER, ToNumeric => TO_NUMERIC, Add => ADD, Sub => SUB,
    Increment => INCREMENT, Decrement => DECREMENT, Mul => MUL, Div => DIV,
    Mod => MOD, Lt => LT, Le => LE, Gt => GT, Ge => GE, GetProp => GET_PROP,
    GetElem => GET_ELEM;
    Jump => JUMP, JumpIfTrue => JUMP_IF_TRUE, JumpIfFalse => JUMP_IF_FALSE
}
const WIDE: u8 = u8::MAX;
const REDUCTION: u8 = WIDE - 1;
const OPERAND_MASK: u64 = 0xfff;
const SPAN_SHIFT: u32 = 52;
const MAX_SPAN: u64 = 1024;

#[derive(Clone, Copy)]
pub(super) struct Word(u64);
impl Word {
    pub(super) fn reduction(index: usize) -> Self {
        Self((index as u64) << 8 | u64::from(REDUCTION))
    }

    pub(super) fn reduction_index(self) -> Option<usize> {
        (self.0 as u8 == REDUCTION).then_some((self.0 >> 8) as usize)
    }

    pub(super) fn pack(inst: Instruction, wide: &mut Vec<Instruction>) -> Self {
        let [a, b, c, d, e] = inst.args;
        if (a | b | c) <= OPERAND_MASK as u32 && d <= u8::MAX.into() && e == 0 {
            Self(
                u64::from(inst.op as u8)
                    | u64::from(a) << 8
                    | u64::from(b) << 20
                    | u64::from(c) << 32
                    | u64::from(d) << 44,
            )
        } else {
            let index = wide.len() as u64;
            wide.push(inst);
            Self(index << 8 | u64::from(WIDE))
        }
    }

    pub(super) fn set_spans(code: &mut [Self]) {
        let mut tail = 0;
        for word in code.iter_mut().rev() {
            if word.reduction_index().is_some() {
                tail = 0;
                continue;
            }
            // A branch or a potentially effectful instruction may end a span.
            tail = if linear(word.0 as u8) {
                (tail + 1).min(MAX_SPAN)
            } else {
                1
            };
            word.0 = (word.0 & ((1 << SPAN_SHIFT) - 1)) | ((tail - 1) << SPAN_SHIFT);
        }
    }

    pub(super) fn span(self) -> u64 {
        (self.0 >> SPAN_SHIFT) + 1
    }

    pub(super) fn packed_operands(self, op: Op) -> Option<[u32; 4]> {
        (self.0 as u8 == op as u8).then(|| {
            [
                self.a() as u32,
                self.b() as u32,
                self.c() as u32,
                (self.0 >> 44) as u8 as u32,
            ]
        })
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
                (self.0 >> 44) as u8 as u32,
                0,
            ],
        }
    }

    fn a(self) -> usize {
        ((self.0 >> 8) & OPERAND_MASK) as usize
    }
    fn b(self) -> usize {
        ((self.0 >> 20) & OPERAND_MASK) as usize
    }
    fn c(self) -> usize {
        ((self.0 >> 32) & OPERAND_MASK) as usize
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
            TO_NUMBER | TO_NUMERIC => {
                let Some(n) = regs[b].as_number() else {
                    return false;
                };
                V::number(n)
            }
            ADD | INCREMENT => numeric!(Add),
            SUB | DECREMENT => numeric!(Sub),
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
        Op::Mod => {
            let numerator = x as u32;
            let denominator = y as u32;
            if x.is_sign_positive()
                && numerator as f64 == x
                && denominator as f64 == y
                && denominator.is_power_of_two()
            {
                V::number(f64::from(numerator & (denominator - 1)))
            } else {
                V::number(x % y)
            }
        }
        Op::Lt => V::bool(x < y),
        Op::Le => V::bool(x <= y),
        Op::Gt => V::bool(x > y),
        Op::Ge => V::bool(x >= y),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_remainder_matches_binary64_at_integer_fast_path_edges() {
        let numerators = [
            0.0,
            -0.0,
            1.0,
            -8.0,
            8.5,
            31.0,
            f64::from(u32::MAX),
            f64::from(u32::MAX) + 1.0,
            f64::INFINITY,
            f64::NAN,
        ];
        let denominators = [
            0.0,
            -0.0,
            1.0,
            2.0,
            -2.0,
            3.0,
            4.5,
            8.0,
            f64::INFINITY,
            f64::NAN,
        ];
        for x in numerators {
            for y in denominators {
                let got = number_binary(Op::Mod, x, y);
                assert_eq!(got.bits(), V::number(x % y).bits(), "{x} % {y}");
            }
        }
    }
}
