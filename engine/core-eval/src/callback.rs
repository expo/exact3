//! Inline map callbacks retain the caller's operand stack. The instruction
//! loop resumes at the innermost callback boundary, including nested maps.
use super::{bounds, Frame, Step, Trap};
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
            op: Opcode::Map,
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
        resume,
        pc: s.pc,
        out: Vec::with_capacity(items.len().min(65536)),
        items: value,
        caller: std::mem::take(&mut f.stack),
        size: bounds::Size::container(),
    };
    f.callbacks.push(callback);
    begin(f)
}
fn begin(f: &mut Frame<'_>) -> Result<(), Trap> {
    let c = f.callbacks.last().unwrap();
    f.list_steps += 1;
    if f.list_steps > 65536 {
        return Err(Trap::IterationLimit { pc: c.pc });
    }
    let Value::List(items) = &c.items else {
        unreachable!()
    };
    let i = c.out.len();
    f.locals.push(items[i].clone());
    f.locals.push(Value::Number(i as f64));
    f.next = c.start;
    Ok(())
}
fn resume(f: &mut Frame<'_>, pc: usize) -> Result<(), Trap> {
    let c = f.callbacks.last_mut().unwrap();
    if f.stack.len() != 1 || f.locals.len() != c.locals + 2 {
        return Err(Trap::Malformed { pc });
    }
    let value = f.stack.pop().unwrap();
    c.size.add(bounds::size(&value, c.pc)?, c.pc)?;
    c.out.push(value);
    f.locals.truncate(c.locals);
    let Value::List(items) = &c.items else {
        unreachable!()
    };
    if c.out.len() < items.len() {
        return begin(f);
    }
    let c = f.callbacks.pop().unwrap();
    f.stack = c.caller;
    f.stack.push(Value::list(c.out));
    Ok(())
}
