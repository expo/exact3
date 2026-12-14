//! Inline list callbacks retain the caller's operand stack. The instruction
//! loop resumes at the innermost callback boundary.
use super::{bounds, expressions, Frame, Handler, Step, Trap, LIST_STEPS};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::{Opcode, Value};

pub(crate) struct Callback {
    pub start: usize,
    pub end: usize,
    pub locals: usize,
    pub resume: fn(&mut Frame<'_>, usize) -> Result<(), Trap>,
    pc: usize,
    items: Value,
    out: Vec<Value>,
    caller: Vec<Value>,
    size: bounds::Size,
    index: usize,
}
pub fn bind(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let value = f.pop(s.pc)?;
    f.locals.push(value);
    Ok(())
}
pub fn local(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let i = s.operand as u16;
    let value = f
        .locals
        .get(i as usize)
        .ok_or(Trap::BadScope { pc: s.pc, depth: i })?;
    f.stack.push(value.clone());
    Ok(())
}
pub fn drop_local(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    if f.callbacks
        .last()
        .is_some_and(|c| f.locals.len() <= c.locals + 2)
    {
        return Err(Trap::Malformed { pc: s.pc });
    }
    f.locals.pop().ok_or(Trap::StackUnderflow { pc: s.pc })?;
    Ok(())
}
pub fn map(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    enter::<false>(f, s)
}

pub fn filter(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    enter::<true>(f, s)
}

fn enter<const FILTER: bool>(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
    let end = s.operand as usize;
    if end < f.next || f.callbacks.last().is_some_and(|c| end > c.end) {
        return Err(Trap::BadJump {
            pc: s.pc,
            target: f.wire(end),
        });
    }
    let value = f.pop(s.pc)?;
    let Value::List(items) = &value else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: if FILTER { Opcode::Filter } else { Opcode::Map },
        });
    };
    if items.is_empty() {
        f.next = end;
        f.stack.push(value);
        return Ok(());
    }
    let callback = Callback {
        start: f.next,
        end,
        locals: f.locals.len(),
        resume: resume::<FILTER>,
        pc: s.pc,
        out: if FILTER {
            Vec::new()
        } else {
            Vec::with_capacity(items.len().min(LIST_STEPS))
        },
        items: value,
        caller: core::mem::take(&mut f.stack),
        size: bounds::Size::container(),
        index: 0,
    };
    f.callbacks.push(callback);
    begin(f)
}
fn begin(f: &mut Frame<'_>) -> Result<(), Trap> {
    let c = f.callbacks.last().unwrap();
    f.fuel.lists += 1;
    if f.fuel.lists > LIST_STEPS {
        return Err(Trap::IterationLimit { pc: c.pc });
    }
    let Value::List(items) = &c.items else {
        unreachable!()
    };
    let i = c.index;
    f.locals.push(items[i].clone());
    f.locals.push(Value::Number(i as f64));
    f.next = c.start;
    Ok(())
}
fn resume<const FILTER: bool>(f: &mut Frame<'_>, pc: usize) -> Result<(), Trap> {
    let c = f.callbacks.last_mut().unwrap();
    if f.stack.len() != 1 || f.locals.len() != c.locals + 2 {
        return Err(Trap::Malformed { pc });
    }
    let value = f.stack.pop().unwrap();
    let Value::List(items) = &c.items else {
        unreachable!()
    };
    let kept = if FILTER {
        match value {
            Value::Bool(true) => Some(items[c.index].clone()),
            Value::Bool(false) => None,
            _ => {
                return Err(Trap::TypeMismatch {
                    pc: c.pc,
                    op: Opcode::Filter,
                });
            }
        }
    } else {
        Some(value)
    };
    if let Some(kept) = kept {
        c.size.add(bounds::size(&kept, c.pc)?, c.pc)?;
        c.out.push(kept);
    }
    f.locals.truncate(c.locals);
    c.index += 1;
    if c.index < items.len() {
        return begin(f);
    }
    let kept_all = FILTER && c.out.len() == items.len();
    let c = f.callbacks.pop().unwrap();
    f.stack = c.caller;
    // A filter that kept every item is that list, shared, as it is on the runner's VM.
    f.stack.push(if kept_all {
        c.items
    } else {
        Value::list(c.out)
    });
    Ok(())
}

/// Select a single arithmetic operation between an item and a scalar.
/// The scalar must leave exactly one value without reading the item or
/// consuming the caller's stack. No scope reads, calls or branches move.
pub(crate) fn projection(
    bytes: &[u8],
    body: &[(Step, &'static str)],
) -> Option<(Handler, &'static str)> {
    let ((op, _), args) = body.split_last()?;
    let opcode = |s: &Step| Opcode::from_wire(bytes[s.pc]);
    let valid = |item: &Step, scalar: &[(Step, &'static str)]| {
        if opcode(item) != Some(Opcode::LoadLocal) {
            return false;
        }
        let mut depth = 0;
        for (s, _) in scalar {
            match opcode(s) {
                Some(Opcode::Number) => depth += 1,
                Some(Opcode::LoadLocal) if s.operand < item.operand => depth += 1,
                Some(Opcode::Neg) if depth > 0 => (),
                Some(Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div | Opcode::Rem)
                    if depth >= 2 =>
                {
                    depth -= 1
                }
                _ => return false,
            }
        }
        depth == 1
    };
    let ((first, _), right) = args.split_first()?;
    let ((last, _), left) = args.split_last()?;
    if valid(first, right) {
        expressions::select_projection(opcode(op)?, true)
    } else if valid(last, left) {
        expressions::select_projection(opcode(op)?, false)
    } else {
        None
    }
}

pub(crate) fn project<const LEFT: bool>(
    f: &mut Frame<'_>,
    s: &Step,
    op: Opcode,
    binary: fn(f64, f64) -> f64,
) -> Result<(), Trap> {
    let end = s.operand as usize;
    let Some((terminal, args)) = f.steps.get(f.next..end).and_then(|body| body.split_last()) else {
        return map(f, s);
    };
    let parts = if LEFT {
        args.split_first()
    } else {
        args.split_last()
    };
    let Some((item, scalar)) = parts else {
        return map(f, s);
    };
    let Some(Value::List(items)) = f.stack.last() else {
        return map(f, s);
    };
    let n = items.len();
    // The ordinary callback determines the first refusal if fuel runs out.
    if n == 0
        || item.operand as usize != f.locals.len()
        || n > LIST_STEPS.saturating_sub(f.fuel.lists)
        || f.callbacks.last().is_some_and(|parent| end > parent.end)
    {
        return map(f, s);
    }
    for term in scalar {
        (term.run)(f, term)?;
    }
    let mismatch = || terminal.mismatch(op);
    let constant = f.pop(s.pc)?.as_number().ok_or_else(mismatch)?;
    let Value::List(items) = f.pop(s.pc)? else {
        return Err(mismatch());
    };
    // One number per charged step always fits the container extent.
    let mut out = Vec::with_capacity(n);
    for item in &items {
        let x = item.as_number().ok_or_else(mismatch)?;
        out.push(Value::Number(if LEFT {
            binary(x, constant)
        } else {
            binary(constant, x)
        }));
    }
    f.fuel.lists += n;
    f.stack.push(Value::list(out));
    f.next = end;
    Ok(())
}
