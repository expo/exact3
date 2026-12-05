//! Inline list callbacks retain the caller's operand stack. The instruction
//! loop resumes at the innermost callback boundary.
use super::{bounds, Frame, Step, Trap};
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
            Vec::with_capacity(items.len().min(65536))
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
    if f.fuel.lists > 65536 {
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
                })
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
