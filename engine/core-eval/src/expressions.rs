use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::strings::MAX_STRING;

pub fn unit(f: &mut Frame<'_>, _: &Step) -> Result<(), Trap> {
    f.stack.push(Value::Unit);
    Ok(())
}
pub fn boolean(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    f.stack.push(Value::Bool(s.operand != 0));
    Ok(())
}
pub fn param(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    if f.depth != 0 {
        return Err(Trap::BadParam {
            pc: s.pc,
            index: s.operand as u16,
        });
    }
    f.stack.push(f.scope.param(s.operand as u16, s.pc)?);
    Ok(())
}
pub fn index(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let depth = f.cut.checked_add(s.operand as u16).ok_or(Trap::BadScope {
        pc: s.pc,
        depth: u16::MAX,
    })?;
    f.stack.push(f.scope.index(depth, s.pc)?);
    Ok(())
}
pub fn item(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let depth = f.cut.checked_add(s.operand as u16).ok_or(Trap::BadScope {
        pc: s.pc,
        depth: u16::MAX,
    })?;
    f.stack.push(f.scope.item(depth, s.pc)?);
    Ok(())
}
pub fn bound(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let depth = f.cut.checked_add(s.operand as u16).ok_or(Trap::BadScope {
        pc: s.pc,
        depth: u16::MAX,
    })?;
    f.stack.push(f.scope.bound(depth, s.pc)?);
    Ok(())
}

pub fn field(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let Value::Record(fields) = f.pop(s.pc)? else {
        return Err(s.mismatch(Opcode::Field));
    };
    let index = s.operand as u16;
    f.stack.push(
        fields
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadField { pc: s.pc, index })?,
    );
    Ok(())
}
pub fn concat(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let b = f.pop(s.pc)?;
    let a = f.pop(s.pc)?;
    let (Some(a), Some(b)) = (a.as_str(), b.as_str()) else {
        return Err(s.mismatch(Opcode::Concat));
    };
    if a.len().saturating_add(b.len()) > MAX_STRING {
        return Err(Trap::StringTooLong { pc: s.pc });
    }
    f.stack.push(Value::str(&[a, b].concat()));
    Ok(())
}
fn arithmetic(
    f: &mut Frame<'_>,
    s: &Step,
    op: Opcode,
    binary: fn(f64, f64) -> f64,
) -> Result<(), Trap> {
    let b = f.pop(s.pc)?;
    let a = f.pop(s.pc)?;
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            f.stack.push(Value::Number(binary(a, b)));
            Ok(())
        }
        (Value::Float(a), Value::Float(b))
        | (Value::Float(a), Value::Number(b))
        | (Value::Number(a), Value::Float(b)) => {
            let out = exact_plan::numeric::canonical_f64(binary(a, b))
                .ok_or(Trap::NumericFault { pc: s.pc })?;
            f.stack.push(Value::Float(out));
            Ok(())
        }
        _ => Err(s.mismatch(op)),
    }
}
pub fn int_lit(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let raw = f64::from_bits(s.operand);
    let i = exact_plan::numeric::float_to_int(raw, exact_plan::numeric::FLOAT_TO_INT_TRUNC)
        .filter(|i| (*i as f64) == raw)
        .ok_or(Trap::NumericFault { pc: s.pc })?;
    f.stack.push(Value::Int(i));
    Ok(())
}
fn i53_binary(
    f: &mut Frame<'_>,
    s: &Step,
    op: Opcode,
    func: fn(i64, i64) -> Option<i64>,
) -> Result<(), Trap> {
    let b = f.pop(s.pc)?;
    let (Value::Int(a), Value::Int(b)) = (f.pop(s.pc)?, b) else {
        return Err(s.mismatch(op));
    };
    let r = func(a, b).ok_or(Trap::NumericFault { pc: s.pc })?;
    f.stack.push(Value::Int(r));
    Ok(())
}
pub fn i53_add(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    i53_binary(f, s, Opcode::I53Add, exact_plan::numeric::i53_add)
}
pub fn i53_sub(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    i53_binary(f, s, Opcode::I53Sub, exact_plan::numeric::i53_sub)
}
pub fn i53_mul(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    i53_binary(f, s, Opcode::I53Mul, exact_plan::numeric::i53_mul)
}
pub fn i53_div(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    i53_binary(f, s, Opcode::I53Div, exact_plan::numeric::i53_div)
}
pub fn i53_rem(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    i53_binary(f, s, Opcode::I53Rem, exact_plan::numeric::i53_rem)
}
pub fn i53_neg(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let Value::Int(a) = f.pop(s.pc)? else {
        return Err(s.mismatch(Opcode::I53Neg));
    };
    let r = exact_plan::numeric::i53_neg(a).ok_or(Trap::NumericFault { pc: s.pc })?;
    f.stack.push(Value::Int(r));
    Ok(())
}
pub fn int_to_float(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let Value::Int(a) = f.pop(s.pc)? else {
        return Err(s.mismatch(Opcode::IntToFloat));
    };
    if !exact_plan::numeric::is_i53(a) {
        return Err(Trap::NumericFault { pc: s.pc });
    }
    f.stack
        .push(Value::Float(if a == 0 { 0.0 } else { a as f64 }));
    Ok(())
}
pub fn float_to_int(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let v = f.pop(s.pc)?;
    let n = match v {
        Value::Float(x) | Value::Number(x) => x,
        _ => return Err(s.mismatch(Opcode::FloatToInt)),
    };
    let i = exact_plan::numeric::float_to_int(n, s.operand as u8)
        .ok_or(Trap::NumericFault { pc: s.pc })?;
    f.stack.push(Value::Int(i));
    Ok(())
}
pub fn add(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    arithmetic(f, s, Opcode::Add, |a, b| a + b)
}
pub fn mul(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    arithmetic(f, s, Opcode::Mul, |a, b| a * b)
}
/// IEEE division, as the current engine divides: a zero divisor gives an infinity or
/// NaN, which the state and argument boundaries refuse as non-finite.
pub fn div(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    arithmetic(f, s, Opcode::Div, |a, b| a / b)
}
pub fn neg(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    match f.pop(s.pc)? {
        Value::Number(n) => {
            f.stack.push(Value::Number(-n));
            Ok(())
        }
        Value::Float(n) => {
            let out =
                exact_plan::numeric::canonical_f64(-n).ok_or(Trap::NumericFault { pc: s.pc })?;
            f.stack.push(Value::Float(out));
            Ok(())
        }
        _ => Err(s.mismatch(Opcode::Neg)),
    }
}
pub fn equal(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let same_requested = s.operand == 0;
    let op = if same_requested {
        Opcode::Eq
    } else {
        Opcode::Ne
    };
    let b = f.pop(s.pc)?;
    let a = f.pop(s.pc)?;
    let same = compare(&a, &b, false).ok_or(s.mismatch(op))?;
    f.stack.push(Value::Bool(same == same_requested));
    Ok(())
}
pub(crate) fn compare(a: &Value, b: &Value, bits: bool) -> Option<bool> {
    Some(match (a, b) {
        (Value::Number(a), Value::Number(b)) if bits => a.to_bits() == b.to_bits(),
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Float(a), Value::Float(b))
        | (Value::Float(a), Value::Number(b))
        | (Value::Number(a), Value::Float(b))
            if bits =>
        {
            a.to_bits() == b.to_bits()
        }
        (Value::Float(a), Value::Float(b))
        | (Value::Float(a), Value::Number(b))
        | (Value::Number(a), Value::Float(b)) => a == b,
        // One allocation holds the same bits; equality must still read a NaN.
        (Value::List(a), Value::List(b)) | (Value::Record(a), Value::Record(b))
            if bits && exact_plan::Items::ptr_eq(a, b) =>
        {
            true
        }
        (Value::List(a), Value::List(b)) | (Value::Record(a), Value::Record(b)) => {
            if a.len() != b.len() {
                return Some(false);
            }
            for (a, b) in a.iter().zip(b.iter()) {
                if !compare(a, b, bits)? {
                    return Some(false);
                }
            }
            true
        }
        (Value::Option(Some(a)), Value::Option(Some(b))) => compare(a, b, bits)?,
        (Value::Option(a), Value::Option(b)) => a.is_none() && b.is_none(),
        (Value::Unit, Value::Unit) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        _ => a.as_str()? == b.as_str()?,
    })
}
pub fn jump(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let next = s.operand as usize;
    if next < f.next || f.callbacks.last().is_some_and(|c| next > c.end) {
        return Err(Trap::BadJump {
            pc: s.pc,
            target: f.wire(next),
        });
    }
    f.next = next;
    Ok(())
}
pub fn conditional(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    match f.pop(s.pc)? {
        Value::Bool(true) => Ok(()),
        Value::Bool(false) => jump(f, s),
        _ => Err(s.mismatch(Opcode::JumpIfFalse)),
    }
}
pub fn none(f: &mut Frame<'_>, _: &Step) -> Result<(), Trap> {
    f.stack.push(Value::NONE);
    Ok(())
}
pub fn some(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let v = Value::some(f.pop(s.pc)?);
    bounds::check(&v, s.pc)?;
    f.stack.push(v);
    Ok(())
}
fn collect(
    f: &mut Frame<'_>,
    pc: usize,
    count: usize,
    build: fn(Vec<Value>) -> Value,
) -> Result<(), Trap> {
    let at = f
        .stack
        .len()
        .checked_sub(count)
        .ok_or(Trap::StackUnderflow { pc })?;
    let value = build(f.stack.split_off(at));
    bounds::check(&value, pc)?;
    f.stack.push(value);
    Ok(())
}
pub fn record(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let n = f
        .scope
        .resolve_record_arity(f.plan, s.operand as u32, s.pc)?;
    collect(f, s.pc, n, Value::record)
}
pub fn list(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    collect(f, s.pc, s.operand as usize, Value::list)
}

pub fn greater(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    ordered(f, s, Opcode::Gt, f64::gt, core::cmp::Ordering::is_gt)
}
pub fn not(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let Value::Bool(value) = f.pop(s.pc)? else {
        return Err(s.mismatch(Opcode::Not));
    };
    f.stack.push(Value::Bool(!value));
    Ok(())
}
pub fn if_none(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    match f.stack.last().ok_or(Trap::StackUnderflow { pc: s.pc })? {
        Value::Option(None) => jump(f, s),
        Value::Option(Some(_)) => Ok(()),
        _ => Err(s.mismatch(Opcode::JumpIfNone)),
    }
}
pub fn pop(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    f.pop(s.pc).map(drop)
}
pub fn unwrap(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let value = match f.pop(s.pc)? {
        Value::Option(Some(value)) => (*value).clone(),
        Value::Option(None) => return Err(Trap::UnwrapNone { pc: s.pc }),
        _ => return Err(s.mismatch(Opcode::Unwrap)),
    };
    f.stack.push(value);
    Ok(())
}
/// IEEE subtraction, as the current engine and the reference subtract.
pub fn sub(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    arithmetic(f, s, Opcode::Sub, |a, b| a - b)
}
/// The remainder of C's `fmod`, exact and with the dividend's sign: a zero divisor or an
/// infinite dividend gives NaN, which the state and argument boundaries refuse as
/// non-finite.
pub fn rem(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    arithmetic(f, s, Opcode::Rem, |a, b| a % b)
}
/// Two numbers by IEEE order, where every test of a NaN is false, or two strings by
/// UTF-16 code units, as `greater` orders them; any other pair is a type mismatch.
fn ordered(
    f: &mut Frame<'_>,
    s: &Step,
    op: Opcode,
    numbers: fn(&f64, &f64) -> bool,
    texts: fn(core::cmp::Ordering) -> bool,
) -> Result<(), Trap> {
    let right = f.pop(s.pc)?;
    let left = f.pop(s.pc)?;
    let holds = match (&left, &right) {
        (Value::Number(a), Value::Number(b))
        | (Value::Float(a), Value::Float(b))
        | (Value::Float(a), Value::Number(b))
        | (Value::Number(a), Value::Float(b)) => numbers(a, b),
        (Value::Int(a), Value::Int(b)) => texts(a.cmp(b)),
        _ => {
            let a = left.as_str().ok_or(s.mismatch(op))?;
            let b = right.as_str().ok_or(s.mismatch(op))?;
            if f.scope.unicode_scalar_order() {
                // Valid UTF-8 byte order IS Unicode scalar value order (`U+E000 < U+10000`).
                texts(a.cmp(b))
            } else {
                texts(strings::order(a, b))
            }
        }
    };
    f.stack.push(Value::Bool(holds));
    Ok(())
}
pub fn less(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    ordered(f, s, Opcode::Lt, f64::lt, core::cmp::Ordering::is_lt)
}
pub fn at_most(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    ordered(f, s, Opcode::Le, f64::le, core::cmp::Ordering::is_le)
}
pub fn at_least(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    ordered(f, s, Opcode::Ge, f64::ge, core::cmp::Ordering::is_ge)
}
