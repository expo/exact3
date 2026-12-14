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
    let total = a.len().saturating_add(b.len());
    if total > MAX_STRING {
        return Err(Trap::StringTooLong { pc: s.pc });
    }
    if total <= 32 {
        let mut buf = [0u8; 32];
        buf[..a.len()].copy_from_slice(a.as_bytes());
        buf[a.len()..total].copy_from_slice(b.as_bytes());
        // SAFETY: `a` and `b` are valid UTF-8 strings.
        let joined = core::str::from_utf8(&buf[..total]).unwrap();
        f.stack.push(Value::str(joined));
    } else {
        let mut s = alloc::string::String::with_capacity(total);
        s.push_str(a);
        s.push_str(b);
        f.stack.push(Value::str(&s));
    }
    Ok(())
}
fn arithmetic(
    f: &mut Frame<'_>,
    s: &Step,
    op: Opcode,
    binary: fn(f64, f64) -> f64,
) -> Result<(), Trap> {
    let b = f.pop(s.pc)?;
    let (Value::Number(a), Value::Number(b)) = (f.pop(s.pc)?, b) else {
        return Err(s.mismatch(op));
    };
    f.stack.push(Value::Number(binary(a, b)));
    Ok(())
}
// A projected operation uses the scalar operation with identical operand order.
macro_rules! numeric {
    ($($opcode:ident => $run:ident, $project:ident, $binary:expr;)+) => {
        $(
            pub fn $run(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
                arithmetic(f, s, Opcode::$opcode, $binary)
            }

            pub fn $project<const LEFT: bool>(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
                callback::project::<LEFT>(f, s, Opcode::$opcode, $binary)
            }
        )+
        pub(crate) fn select_projection(op: Opcode, left: bool) -> Option<(Handler, &'static str)> {
            match (op, left) {
                $(
                    (Opcode::$opcode, true) => Some(($project::<true>, concat!("op::", stringify!($project), "::<true>"))),
                    (Opcode::$opcode, false) => Some(($project::<false>, concat!("op::", stringify!($project), "::<false>"))),
                )+
                _ => None,
            }
        }
    };
}

numeric! {
    Add => add, project_add, |a, b| a + b;
    Sub => sub, project_sub, |a, b| a - b;
    Mul => mul, project_mul, |a, b| a * b;
    // IEEE division and remainder preserve non-finite values until a boundary checks them.
    Div => div, project_div, |a, b| a / b;
    Rem => rem, project_rem, rem_f64;
}

pub fn neg(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let n = f.pop(s.pc)?.as_number().ok_or(s.mismatch(Opcode::Neg))?;
    f.stack.push(Value::Number(-n));
    Ok(())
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
    build: fn(exact_plan::Items) -> Value,
) -> Result<(), Trap> {
    let at = f
        .stack
        .len()
        .checked_sub(count)
        .ok_or(Trap::StackUnderflow { pc })?;
    let value = build(f.stack.drain(at..).into());
    bounds::check(&value, pc)?;
    f.stack.push(value);
    Ok(())
}
pub fn record(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let ty = f.plan.types.get(s.operand as usize);
    let n = ty.ok_or(Trap::Malformed { pc: s.pc })?.fields.len as usize;
    collect(f, s.pc, n, Value::Record)
}
pub fn list(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    collect(f, s.pc, s.operand as usize, Value::List)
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
/// Preserve the sign of the dividend for an exact zero remainder.
pub(crate) fn rem_f64(a: f64, b: f64) -> f64 {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    if a.abs() < EXACT && b.abs() < EXACT && b != 0.0 {
        let (ai, bi) = (a as i64, b as i64);
        if ai as f64 == a && bi as f64 == b {
            let r = (ai % bi) as f64;
            return if r == 0.0 && a.is_sign_negative() {
                -0.0
            } else {
                r
            };
        }
    }
    a % b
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
        (Value::Number(a), Value::Number(b)) => numbers(a, b),
        _ => texts(strings::order(
            left.as_str().ok_or(s.mismatch(op))?,
            right.as_str().ok_or(s.mismatch(op))?,
        )),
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

#[cfg(test)]
mod tests {
    use super::rem_f64;

    #[test]
    fn rem_f64_matches_fmod_on_integers_signs_and_edges() {
        let cases: &[f64] = &[
            0.0,
            -0.0,
            1.0,
            -1.0,
            2.0,
            -2.0,
            3.0,
            -3.0,
            5.0,
            -5.0,
            6.0,
            -6.0,
            17.0,
            -17.0,
            0.5,
            -0.5,
            2.5,
            -2.5,
            9_007_199_254_740_991.0,
            -9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            -9_007_199_254_740_992.0,
            1e20,
            -1e20,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ];
        for &a in cases {
            for &b in cases {
                let got = rem_f64(a, b);
                let want = a % b;
                if want.is_nan() {
                    assert!(got.is_nan(), "expected NaN for {a:?} % {b:?}, got {got:?}");
                } else {
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "mismatch for {a:?} % {b:?}: got {got:?} ({:#x}), want {want:?} ({:#x})",
                        got.to_bits(),
                        want.to_bits(),
                    );
                }
            }
        }
    }
}
