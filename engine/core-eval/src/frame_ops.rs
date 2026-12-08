//! Dedicated `core-link`-isolated bytecode step handlers for Format-7 PIC
//! `ComponentDef` frames (`code_owner_def >= 1`, `LLP 1228.002` D2.2).
//!
//! Root-only products (including `apps/hello`) never reference this module, so
//! every symbol here is dead-code-eliminated from root-only binaries (`0 B`
//! delta in `apps/hello.so`).

use crate::{bounds, calls, expressions, native_props, Trap};
use alloc::{rc::Rc, vec::Vec};
use exact_plan::{bytes::Reader, EnvKey, Opcode, Stdlib, TypesId, Value};

/// Frame-aware evaluation scope bound to one explicit `(frame, scope, code_owner_def)`
/// and `ReadDomain` (`LLP 1228.002` D2.1).
pub trait FrameScope {
    /// Resolve a def-local `ImportKind::Str` index (or global `StrId` for `def 0`) to text.
    fn resolve_str(&self, index: u32, pc: usize) -> Result<&str, Trap>;

    /// Resolve a def-local `ImportKind::Type` index (or global `TypesId` for `def 0`)
    /// and return its global [`TypesId`] plus field count.
    fn resolve_record_type(&self, index: u32, pc: usize) -> Result<(TypesId, usize), Trap>;

    /// Read a def-local state slot in the active `(frame, arm_occurrence, read_domain)`.
    fn load_slot(&mut self, local_slot: u32, pc: usize) -> Result<Value, Trap>;

    /// Stage a write to a def-local state slot in the active frame's L1 journal.
    fn store_slot(&mut self, local_slot: u32, value: Value, pc: usize) -> Result<(), Trap>;

    /// Read a def-local derive (prop, context, slot_param, ordinary, or event_guard).
    fn load_derive(&mut self, local_derive: u32, pc: usize) -> Result<Value, Trap>;

    /// Read a def-local resource value or status (`0=value, 1=pending, 2=failed, 3=failure, 4=current`).
    fn load_resource(&mut self, local_resource: u32, facet: u8, pc: usize) -> Result<Value, Trap>;

    /// Read a def-local mutation status (`0=pending, 1=failed, 2=failure`).
    fn load_mutation(&mut self, local_mutation: u32, facet: u8, pc: usize) -> Result<Value, Trap>;

    /// Stage a `Send` on a def-local mutation with a def-local `Str` import source name.
    fn send(
        &mut self,
        local_mutation: u32,
        str_import: u32,
        args: Vec<Value>,
        pc: usize,
    ) -> Result<(), Trap>;

    /// Stage a `Refresh` on a def-local resource.
    fn refresh(&mut self, local_resource: u32, pc: usize) -> Result<(), Trap>;

    /// Stage a host `Command` naming a def-local `Str` import.
    fn command(&mut self, str_import: u32, args: Vec<Value>, pc: usize) -> Result<(), Trap>;

    /// Stage a def-local `CollectionWrite(site)`.
    fn collection_write(
        &mut self,
        local_site: u16,
        payload: Value,
        pc: usize,
    ) -> Result<Value, Trap>;

    /// Read a `CollectionStatus(packed)` facet.
    fn collection_status(&mut self, packed: u16, pc: usize) -> Result<Value, Trap>;

    /// Read a fixed-enum host environment value (`Opcode::LoadEnv`).
    fn load_env(&self, key: EnvKey, pc: usize) -> Result<Value, Trap>;

    /// Read an action parameter (`LoadParam`).
    fn load_param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadParam { pc, index })
    }

    /// Read a captured lexical `for` item (`LoadItem`).
    fn load_item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }

    /// Read a captured lexical `for` index (`LoadIndex`).
    fn load_index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }

    /// Read a captured lexical `match` binding (`LoadBound`).
    fn load_bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        Err(Trap::BadScope { pc, depth })
    }

    /// Optional monotonic clock (`performanceNow`).
    fn clock(&mut self) -> Option<f64> {
        None
    }
}

/// One resolved PIC frame step instruction.
#[derive(Clone)]
pub struct FrameStep {
    /// Isolated step handler function pointer.
    pub run: fn(&mut PicVm<'_>, &FrameStep) -> Result<(), Trap>,
    /// Original byte offset within the owning def's body.
    pub pc: usize,
    /// Packed operand payload.
    pub operand: u64,
}

struct PicCallback {
    start: usize,
    end: usize,
    is_filter: bool,
    items: exact_plan::Items,
    index: usize,
    out: Vec<Value>,
}

/// Isolated VM execution frame for PIC component bodies (`code_owner_def >= 1`).
pub struct PicVm<'a> {
    steps: &'a [FrameStep],
    callbacks: Vec<PicCallback>,
    locals: Vec<Value>,
    stack: Vec<Value>,
    scope: &'a mut dyn FrameScope,
    next: usize,
    lists_fuel: usize,
    result: Option<Value>,
}

impl PicVm<'_> {
    #[inline]
    fn pop(&mut self, pc: usize) -> Result<Value, Trap> {
        self.stack.pop().ok_or(Trap::StackUnderflow { pc })
    }
}

/// Execute lowered PIC [`FrameStep`]s strictly against `scope`'s explicit
/// `(frame, scope, code_owner_def, read_domain)`.
pub fn run_pic(steps: &[FrameStep], scope: &mut dyn FrameScope) -> Result<Value, Trap> {
    let mut vm = PicVm {
        steps,
        callbacks: Vec::new(),
        locals: Vec::new(),
        stack: Vec::new(),
        scope,
        next: 0,
        lists_fuel: 0,
        result: None,
    };
    loop {
        if let Some(cb) = vm.callbacks.last() {
            if vm.next == cb.end {
                resume_callback(&mut vm)?;
                continue;
            }
        }
        let Some(step) = vm.steps.get(vm.next) else {
            return Err(Trap::NoResult);
        };
        vm.next += 1;
        (step.run)(&mut vm, step)?;
        if let Some(res) = vm.result.take() {
            return Ok(res);
        }
    }
}

fn resume_callback(vm: &mut PicVm<'_>) -> Result<(), Trap> {
    let pc = vm.steps.get(vm.next).map_or(0, |s| s.pc);
    let val = vm.pop(pc)?;
    vm.locals.truncate(vm.locals.len().saturating_sub(2));
    let mut cb = vm.callbacks.pop().expect("active callback");
    if cb.is_filter {
        let Value::Bool(keep) = val else {
            return Err(Trap::TypeMismatch {
                pc,
                op: Opcode::Filter,
            });
        };
        if keep {
            cb.out.push(cb.items[cb.index].clone());
        }
    } else {
        cb.out.push(val);
    }
    cb.index += 1;
    if cb.index < cb.items.len() {
        vm.lists_fuel += 1;
        if vm.lists_fuel > 65_536 {
            return Err(Trap::IterationLimit { pc });
        }
        let next_item = cb.items[cb.index].clone();
        let next_idx = Value::Number(cb.index as f64);
        let start = cb.start;
        vm.locals.push(next_item);
        vm.locals.push(next_idx);
        vm.callbacks.push(cb);
        vm.next = start;
        return Ok(());
    }
    let out = Value::list(cb.out);
    bounds::check(&out, pc)?;
    vm.stack.push(out);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::LoadSlot` (`LLP 1228.002` D2.2).
pub fn exec_frame_load_slot(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let val = vm.scope.load_slot(s.operand as u32, s.pc)?;
    vm.stack.push(val);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::StoreSlot` (`LLP 1228.002` D2.2).
pub fn exec_frame_store_slot(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    if !vm.callbacks.is_empty() {
        return Err(Trap::Malformed { pc: s.pc });
    }
    let val = vm.pop(s.pc)?;
    vm.scope.store_slot(s.operand as u32, val, s.pc)
}

/// Dedicated frame-indexed handler for `Opcode::LoadDerive` (`LLP 1228.002` D2.2).
pub fn exec_frame_load_derive(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let val = vm.scope.load_derive(s.operand as u32, s.pc)?;
    vm.stack.push(val);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::Str` (`LLP 1228.002` D2.2).
pub fn exec_frame_str(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let text = vm.scope.resolve_str(s.operand as u32, s.pc)?;
    vm.stack.push(Value::str(text));
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::LoadEnv` (`LLP 1228.002` D1.1 / D2.2).
pub fn exec_load_env(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let key = EnvKey::from_wire(s.operand as u8).ok_or(Trap::Malformed { pc: s.pc })?;
    let val = vm.scope.load_env(key, s.pc)?;
    vm.stack.push(val);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::Record` resolving `ImportKind::Type`.
pub fn exec_frame_record(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let (_, arity) = vm.scope.resolve_record_type(s.operand as u32, s.pc)?;
    let start = vm
        .stack
        .len()
        .checked_sub(arity)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let fields = vm.stack.split_off(start);
    let rec = Value::record(fields);
    bounds::check(&rec, s.pc)?;
    vm.stack.push(rec);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::Send`.
pub fn exec_frame_send(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    if !vm.callbacks.is_empty() {
        return Err(Trap::Malformed { pc: s.pc });
    }
    let mutation = (s.operand >> 40) as u32;
    let source_import = ((s.operand >> 16) & 0xff_ffff) as u32;
    let arity = (s.operand & 0xffff) as usize;
    let start = vm
        .stack
        .len()
        .checked_sub(arity)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let args = vm.stack.split_off(start);
    vm.scope.send(mutation, source_import, args, s.pc)
}

/// Dedicated frame-indexed handler for `Opcode::Command`.
pub fn exec_frame_command(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    if !vm.callbacks.is_empty() {
        return Err(Trap::Malformed { pc: s.pc });
    }
    let str_import = (s.operand >> 16) as u32;
    let arity = (s.operand & 0xffff) as usize;
    let start = vm
        .stack
        .len()
        .checked_sub(arity)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let args = vm.stack.split_off(start);
    vm.scope.command(str_import, args, s.pc)
}

/// Dedicated frame-indexed handler for `Opcode::CollectionWrite`.
pub fn exec_frame_collection_write(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    if !vm.callbacks.is_empty() {
        return Err(Trap::Malformed { pc: s.pc });
    }
    let payload = vm.pop(s.pc)?;
    let out = vm.scope.collection_write(s.operand as u16, payload, s.pc)?;
    vm.stack.push(out);
    Ok(())
}

/// Dedicated frame-indexed handler for `Opcode::CollectionStatus`.
pub fn exec_frame_collection_status(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let out = vm.scope.collection_status(s.operand as u16, s.pc)?;
    vm.stack.push(out);
    Ok(())
}

fn op_number(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.stack.push(Value::Number(f64::from_bits(s.operand)));
    Ok(())
}
fn op_bool(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.stack.push(Value::Bool(s.operand != 0));
    Ok(())
}
fn op_none(vm: &mut PicVm<'_>, _s: &FrameStep) -> Result<(), Trap> {
    vm.stack.push(Value::Option(None));
    Ok(())
}
fn op_unit(vm: &mut PicVm<'_>, _s: &FrameStep) -> Result<(), Trap> {
    vm.stack.push(Value::Unit);
    Ok(())
}
fn op_some(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.pop(s.pc)?;
    let out = Value::Option(Some(Rc::new(v)));
    bounds::check(&out, s.pc)?;
    vm.stack.push(out);
    Ok(())
}
fn op_unwrap(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    match vm.pop(s.pc)? {
        Value::Option(Some(v)) => {
            vm.stack.push((*v).clone());
            Ok(())
        }
        Value::Option(None) => Err(Trap::UnwrapNone { pc: s.pc }),
        _ => Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Unwrap,
        }),
    }
}
fn op_pop(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.pop(s.pc)?;
    Ok(())
}
fn op_load_param(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_param(s.operand as u16, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_load_item(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_item(s.operand as u16, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_load_index(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_index(s.operand as u16, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_load_bound(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_bound(s.operand as u16, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_field(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let Value::Record(fields) = vm.pop(s.pc)? else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Field,
        });
    };
    let idx = s.operand as u16;
    let val = fields
        .get(idx as usize)
        .ok_or(Trap::BadField {
            pc: s.pc,
            index: idx,
        })?
        .clone();
    vm.stack.push(val);
    Ok(())
}
fn op_list(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let n = s.operand as usize;
    let start = vm
        .stack
        .len()
        .checked_sub(n)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let items = vm.stack.split_off(start);
    let out = Value::list(items);
    bounds::check(&out, s.pc)?;
    vm.stack.push(out);
    Ok(())
}
fn op_native_props(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let count = (s.operand as usize)
        .checked_mul(2)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let start = vm
        .stack
        .len()
        .checked_sub(count)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let pairs = vm.stack.split_off(start);
    let json = native_props::serialize(&pairs).ok_or(Trap::TypeMismatch {
        pc: s.pc,
        op: Opcode::NativeProps,
    })?;
    if json.len() > exact_plan::strings::MAX_STRING {
        return Err(Trap::StringTooLong { pc: s.pc });
    }
    vm.stack.push(Value::str(&json));
    Ok(())
}
fn op_bin_num(vm: &mut PicVm<'_>, s: &FrameStep, op: Opcode) -> Result<(), Trap> {
    let r = vm.pop(s.pc)?;
    let l = vm.pop(s.pc)?;
    let (Value::Number(a), Value::Number(b)) = (l, r) else {
        return Err(Trap::TypeMismatch { pc: s.pc, op });
    };
    let out = match op {
        Opcode::Add => Value::Number(a + b),
        Opcode::Sub => Value::Number(a - b),
        Opcode::Mul => Value::Number(a * b),
        Opcode::Div => Value::Number(a / b),
        Opcode::Rem => Value::Number(a % b),
        Opcode::Lt => Value::Bool(a < b),
        Opcode::Le => Value::Bool(a <= b),
        Opcode::Gt => Value::Bool(a > b),
        Opcode::Ge => Value::Bool(a >= b),
        _ => unreachable!(),
    };
    vm.stack.push(out);
    Ok(())
}
fn op_add(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Add)
}
fn op_sub(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Sub)
}
fn op_mul(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Mul)
}
fn op_div(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Div)
}
fn op_rem(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Rem)
}
fn op_lt(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Lt)
}
fn op_le(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Le)
}
fn op_gt(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Gt)
}
fn op_ge(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_bin_num(vm, s, Opcode::Ge)
}
fn op_neg(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let Value::Number(a) = vm.pop(s.pc)? else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Neg,
        });
    };
    vm.stack.push(Value::Number(-a));
    Ok(())
}
fn op_not(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let Value::Bool(a) = vm.pop(s.pc)? else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Not,
        });
    };
    vm.stack.push(Value::Bool(!a));
    Ok(())
}
fn op_eq(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let r = vm.pop(s.pc)?;
    let l = vm.pop(s.pc)?;
    let eq = expressions::compare(&l, &r, false).ok_or(Trap::TypeMismatch {
        pc: s.pc,
        op: if s.operand != 0 {
            Opcode::Ne
        } else {
            Opcode::Eq
        },
    })?;
    vm.stack
        .push(Value::Bool(if s.operand != 0 { !eq } else { eq }));
    Ok(())
}
fn op_concat(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let r = vm.pop(s.pc)?;
    let l = vm.pop(s.pc)?;
    let (Some(a), Some(b)) = (l.as_str(), r.as_str()) else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::Concat,
        });
    };
    if a.len().saturating_add(b.len()) > exact_plan::strings::MAX_STRING {
        return Err(Trap::StringTooLong { pc: s.pc });
    }
    let mut out = alloc::string::String::with_capacity(a.len() + b.len());
    out.push_str(a);
    out.push_str(b);
    vm.stack.push(Value::str(&out));
    Ok(())
}
fn op_jump(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.next = s.operand as usize;
    Ok(())
}
fn op_jump_if_false(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let Value::Bool(cond) = vm.pop(s.pc)? else {
        return Err(Trap::TypeMismatch {
            pc: s.pc,
            op: Opcode::JumpIfFalse,
        });
    };
    if !cond {
        vm.next = s.operand as usize;
    }
    Ok(())
}
fn op_jump_if_none(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let Some(top) = vm.stack.last() else {
        return Err(Trap::StackUnderflow { pc: s.pc });
    };
    match top {
        Value::Option(None) => vm.next = s.operand as usize,
        Value::Option(Some(_)) => {}
        _ => {
            return Err(Trap::TypeMismatch {
                pc: s.pc,
                op: Opcode::JumpIfNone,
            });
        }
    }
    Ok(())
}
fn op_bind_local(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.pop(s.pc)?;
    vm.locals.push(v);
    Ok(())
}
fn op_load_local(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let idx = s.operand as u16;
    let v = vm
        .locals
        .get(idx as usize)
        .ok_or(Trap::BadScope {
            pc: s.pc,
            depth: idx,
        })?
        .clone();
    vm.stack.push(v);
    Ok(())
}
fn op_drop_local(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.locals
        .pop()
        .ok_or(Trap::BadScope { pc: s.pc, depth: 0 })?;
    Ok(())
}
fn op_store_local(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let value = vm.pop(s.pc)?;
    crate::op::exec_store_local(
        !vm.callbacks.is_empty(),
        &mut vm.locals,
        s.operand as u16,
        value,
        s.pc,
    )
}
fn op_abort_turn(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    crate::op::exec_abort_turn(!vm.callbacks.is_empty(), s.pc)
}
fn op_resource_facet(vm: &mut PicVm<'_>, s: &FrameStep, facet: u8) -> Result<(), Trap> {
    let v = vm.scope.load_resource(s.operand as u32, facet, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_load_resource(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_resource_facet(vm, s, 0)
}
fn op_pending_resource(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_resource_facet(vm, s, 1)
}
fn op_failed_resource(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_resource_facet(vm, s, 2)
}
fn op_failure_resource(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_resource_facet(vm, s, 3)
}
fn op_current_resource(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_resource_facet(vm, s, 4)
}
fn op_refresh(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    vm.scope.refresh(s.operand as u32, s.pc)
}
fn op_pending_mutation(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_mutation(s.operand as u32, 0, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_failed_mutation(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_mutation(s.operand as u32, 1, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_failure_mutation(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let v = vm.scope.load_mutation(s.operand as u32, 2, s.pc)?;
    vm.stack.push(v);
    Ok(())
}
fn op_call_stdlib(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    let f = Stdlib::from_wire(s.operand as u8).ok_or(Trap::Malformed { pc: s.pc })?;
    let arity = f.arity();
    let start = vm
        .stack
        .len()
        .checked_sub(arity)
        .ok_or(Trap::StackUnderflow { pc: s.pc })?;
    let args = vm.stack.split_off(start);
    let out = match f {
        Stdlib::Length => match &args[0] {
            Value::List(xs) => Value::Number(xs.len() as f64),
            v if v.is_str() => Value::Number(v.as_str().unwrap().encode_utf16().count() as f64),
            _ => {
                return Err(Trap::TypeMismatch {
                    pc: s.pc,
                    op: Opcode::Call,
                })
            }
        },
        Stdlib::IsEmpty => match &args[0] {
            Value::List(xs) => Value::Bool(xs.is_empty()),
            v if v.is_str() => Value::Bool(v.as_str().unwrap().is_empty()),
            _ => {
                return Err(Trap::TypeMismatch {
                    pc: s.pc,
                    op: Opcode::Call,
                })
            }
        },
        Stdlib::ToString => Value::str(&alloc::format!("{:?}", args[0])),
        Stdlib::PerformanceNow => Value::Number(vm.scope.clock().unwrap_or(0.0)),
        _ => {
            let _ = calls::resolve_call;
            return Err(Trap::MissingCapability {
                pc: s.pc,
                capability: f.name(),
            });
        }
    };
    vm.stack.push(out);
    Ok(())
}
fn op_return(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    if !vm.callbacks.is_empty() {
        return Err(Trap::Malformed { pc: s.pc });
    }
    vm.result = Some(vm.stack.pop().unwrap_or(Value::Unit));
    Ok(())
}

fn op_callback(vm: &mut PicVm<'_>, s: &FrameStep, is_filter: bool) -> Result<(), Trap> {
    let op = if is_filter {
        Opcode::Filter
    } else {
        Opcode::Map
    };
    let Value::List(items) = vm.pop(s.pc)? else {
        return Err(Trap::TypeMismatch { pc: s.pc, op });
    };
    let end = s.operand as usize;
    if items.is_empty() {
        vm.stack.push(Value::list(Vec::new()));
        vm.next = end;
        return Ok(());
    }
    vm.lists_fuel += 1;
    if vm.lists_fuel > 65_536 {
        return Err(Trap::IterationLimit { pc: s.pc });
    }
    let first = items[0].clone();
    let start = vm.next;
    vm.locals.push(first);
    vm.locals.push(Value::Number(0.0));
    vm.callbacks.push(PicCallback {
        start,
        end,
        is_filter,
        items,
        index: 0,
        out: Vec::new(),
    });
    Ok(())
}
fn op_map(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_callback(vm, s, false)
}
fn op_filter(vm: &mut PicVm<'_>, s: &FrameStep) -> Result<(), Trap> {
    op_callback(vm, s, true)
}

/// Lower one def-relative PIC bytecode slice into isolated [`FrameStep`]s.
pub fn lower_pic_body(bytes: &[u8]) -> Result<Vec<FrameStep>, alloc::string::String> {
    let mut r = Reader::new(bytes);
    let mut steps = Vec::new();
    let mut jumps = Vec::new();
    while !r.is_empty() {
        let pc = r.position();
        let (op, args) = crate::instruction(&mut r).map_err(|e| alloc::format!("{e:?}"))?;
        let run: fn(&mut PicVm<'_>, &FrameStep) -> Result<(), Trap> = match op {
            Opcode::Number => op_number,
            Opcode::Bool => op_bool,
            Opcode::Str => exec_frame_str,
            Opcode::None => op_none,
            Opcode::Unit => op_unit,
            Opcode::Some => op_some,
            Opcode::LoadSlot => exec_frame_load_slot,
            Opcode::LoadDerive => exec_frame_load_derive,
            Opcode::LoadResource => op_load_resource,
            Opcode::LoadParam => op_load_param,
            Opcode::LoadItem => op_load_item,
            Opcode::LoadBound => op_load_bound,
            Opcode::LoadIndex => op_load_index,
            Opcode::Field => op_field,
            Opcode::Record => exec_frame_record,
            Opcode::List => op_list,
            Opcode::Add => op_add,
            Opcode::Sub => op_sub,
            Opcode::Mul => op_mul,
            Opcode::Div => op_div,
            Opcode::Rem => op_rem,
            Opcode::Neg => op_neg,
            Opcode::Eq | Opcode::Ne => op_eq,
            Opcode::Lt => op_lt,
            Opcode::Le => op_le,
            Opcode::Gt => op_gt,
            Opcode::Ge => op_ge,
            Opcode::Not => op_not,
            Opcode::Concat => op_concat,
            Opcode::Jump => op_jump,
            Opcode::JumpIfFalse => op_jump_if_false,
            Opcode::JumpIfNone => op_jump_if_none,
            Opcode::Unwrap => op_unwrap,
            Opcode::Call => op_call_stdlib,
            Opcode::StoreSlot => exec_frame_store_slot,
            Opcode::Command => exec_frame_command,
            Opcode::Pop => op_pop,
            Opcode::BindLocal => op_bind_local,
            Opcode::LoadLocal => op_load_local,
            Opcode::DropLocal => op_drop_local,
            Opcode::Return => op_return,
            Opcode::Send => exec_frame_send,
            Opcode::Refresh => op_refresh,
            Opcode::PendingResource => op_pending_resource,
            Opcode::PendingMutation => op_pending_mutation,
            Opcode::FailedResource => op_failed_resource,
            Opcode::NativeProps => op_native_props,
            Opcode::FailureResource => op_failure_resource,
            Opcode::FailedMutation => op_failed_mutation,
            Opcode::FailureMutation => op_failure_mutation,
            Opcode::CurrentResource => op_current_resource,
            Opcode::CollectionWrite => exec_frame_collection_write,
            Opcode::CollectionStatus => exec_frame_collection_status,
            Opcode::StoreLocal => op_store_local,
            Opcode::AbortTurn => op_abort_turn,
            Opcode::LoadEnv => exec_load_env,
            Opcode::Map => op_map,
            Opcode::Filter => op_filter,
            Opcode::Emit
            | Opcode::I53Add
            | Opcode::I53Sub
            | Opcode::I53Mul
            | Opcode::I53Div
            | Opcode::I53Rem
            | Opcode::I53Neg
            | Opcode::IntToFloat
            | Opcode::FloatToInt
            | Opcode::LoadSessionSlot
            | Opcode::StoreSessionSlot
            | Opcode::Int => {
                return Err(alloc::format!(
                    "opcode {op:?} awaits Phase 1b unified core-eval"
                ));
            }
        };
        if matches!(
            op,
            Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Map | Opcode::Filter
        ) {
            jumps.push(steps.len());
        }
        let operand = match op {
            Opcode::Ne => 1,
            Opcode::Send => (args[0] << 40) | (args[1] << 16) | args[2],
            Opcode::Command => (args[0] << 16) | (args[1] & 0xffff),
            _ => args[0],
        };
        steps.push(FrameStep { run, pc, operand });
    }
    for idx in jumps {
        let target = steps[idx].operand as usize;
        if target <= steps[idx].pc {
            return Err(alloc::format!("backward jump at {}", steps[idx].pc));
        }
        let next = if target == bytes.len() {
            steps.len()
        } else {
            steps
                .binary_search_by_key(&target, |s| s.pc)
                .map_err(|_| alloc::format!("invalid jump target {target}"))?
        };
        steps[idx].operand = next as u64;
    }
    Ok(steps)
}
