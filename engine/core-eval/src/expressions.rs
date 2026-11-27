use super::*;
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
    f.stack.push(f.scope.param(s.operand as u16, s.pc)?);
    Ok(())
}
pub fn index(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    f.stack.push(f.scope.index(s.operand as u16, s.pc)?);
    Ok(())
}
pub fn item(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    f.stack.push(f.scope.item(s.operand as u16, s.pc)?);
    Ok(())
}

pub fn field(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let Value::Record(fields) = f.pop(s.pc)? else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Field,
        });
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
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Concat,
        });
    };
    if a.len().saturating_add(b.len()) > MAX_STRING {
        return Err(Trap::StringTooLong { pc: s.pc });
    }
    let mut joined = String::with_capacity(a.len() + b.len());
    joined.push_str(a);
    joined.push_str(b);
    f.stack.push(Value::str(&joined));
    Ok(())
}
pub fn equal(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let b = f.pop(s.pc)?;
    let a = f.pop(s.pc)?;
    let v = compare(&a, &b, false).ok_or(Trap::TypeMismatch {
        pc: s.pc,
        op: Opcode::Eq,
    })?;
    f.stack.push(Value::Bool(v));
    Ok(())
}
pub(crate) fn compare(a: &Value, b: &Value, bits: bool) -> Option<bool> {
    Some(match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            if bits {
                a.to_bits() == b.to_bits()
            } else {
                a == b
            }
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
        _ => Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::JumpIfFalse,
        }),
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
    let ty = f.plan.types.get(s.operand as usize);
    let n = ty.ok_or(Trap::Malformed { pc: s.pc })?.fields.len as usize;
    collect(f, s.pc, n, Value::record)
}
pub fn list(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    collect(f, s.pc, s.operand as usize, Value::list)
}
