//! The forms the compiler emits from fuel schedule 11 on: construction on
//! a window, suspension points, argument counts, lazy arrays, fields and
//! private names, spread literals and typed globals. Each answers as
//! `js/vm`'s instruction does; a forwarding thunk is never claimed, so the
//! compiled fallback (a closure and a call) runs instead of a stack closure.
use crate::heap::*;
use crate::value::*;
use exact_js_vm_api::bytecode::{
    Op, SUSPEND_AWAIT, SUSPEND_DELEGATE, SUSPEND_FORWARD, SUSPEND_START,
};

type Run<T> = Result<T, V>;

/// A key value as an atom: a string or symbol names itself, a number its
/// text.
pub unsafe fn key_atom(vm: &mut Vm, k: V) -> Run<u32> {
    if is_str(k) {
        return Ok(vm.atom_of(k));
    }
    // ToPropertyKey: a record by its primitive, any other primitive by its
    // text.
    let k = if is_obj(k) { vm.primitive(k, true)? } else { k };
    if is_str(k) {
        return Ok(vm.atom_of(k));
    }
    let text = vm.to_text(k)?;
    Ok(vm.atom(&text))
}

/// Runs one of the forms at `pc`; `a`, `b`, `c` are the first word's
/// register fields and `y`, `z`, `d` the general form's operands.
#[allow(clippy::too_many_arguments)]
pub unsafe fn exec(
    vm: &mut Vm,
    op: Op,
    pc: *mut u64,
    a: usize,
    b: usize,
    c: usize,
    y: usize,
    z: usize,
    d: usize,
) -> Run<*mut u64> {
    let regs = vm.regs;
    macro_rules! r {
        ($i:expr) => {
            *regs.add($i)
        };
    }
    use Op::*;
    Ok(match op {
        Construct => {
            // `new target(...window)`, as the construct helper takes it.
            let w1 = *pc.add(1);
            let (span, count) = (w1 as u16 as usize, ((w1 >> 16) & 0x7fff) as usize);
            let ret = pc.add(2);
            let after = (*ret.sub(1) >> 32) as u32;
            let at = vm.scratch.len();
            vm.scratch.reserve(count + 2);
            vm.scratch.push(r!(b));
            vm.scratch.push(r!(c));
            vm.scratch
                .extend_from_slice(std::slice::from_raw_parts(regs.add(span), count));
            let from = vm.scratch.as_mut_ptr().add(at);
            let out = crate::native::construct(vm, regs.add(a), from, count + 2, ret);
            vm.scratch.truncate(at);
            let next = out?;
            if next == ret {
                vm.block_charge(after);
            }
            return Ok(next);
        }
        Suspend => {
            let kind = *pc.add(1) as u32;
            let ret = pc.add(2);
            let (received, mode) = (a, b);
            match kind {
                SUSPEND_START => {
                    return crate::generator::start(vm, regs.add(received), Some(mode), ret)
                }
                SUSPEND_DELEGATE => {
                    // Not delegated: the value to send moves to the first
                    // register and the compiled generic path steps the
                    // inner iterator itself.
                    r!(received) = r!(mode);
                    r!(mode) = int(3);
                    let after = (*ret.sub(1) >> 32) as u32;
                    vm.block_charge(after);
                    return Ok(ret);
                }
                SUSPEND_AWAIT => return crate::promises::await_at(vm, received, mode, c, ret),
                _ => {
                    let at = vm.scratch.len();
                    vm.scratch.push(r!(c));
                    vm.scratch.push(boolean(kind == SUSPEND_FORWARD));
                    let from = vm.scratch.as_mut_ptr().add(at);
                    let out =
                        crate::generator::suspend(vm, regs.add(received), Some(mode), from, 2, ret);
                    vm.scratch.truncate(at);
                    return out;
                }
            }
        }
        ArgumentCount => {
            r!(a) = int(((*vm.fp).argc as i32 - 1).max(0));
            pc.add(1)
        }
        LazyArrayLen => {
            let v = r!(b);
            r!(a) = if v == UNDEF {
                int(0)
            } else if is_kind(v, K_ARR) {
                int(vm.array_len(v) as i32)
            } else {
                return Err(vm.leaves_out("the length of a lazy value that is not an array"));
            };
            pc.add(1)
        }
        EnsureArray => {
            if r!(a) == UNDEF {
                vm.make_room(16)?;
                let v = vm.new_array(0);
                *vm.regs.add(a) = v;
            }
            pc.add(1)
        }
        IsForwardingThunk => {
            r!(a) = FALSE;
            pc.add(1)
        }
        StrConcat => {
            let left = vm.to_text(r!(b))?;
            let mut s = left;
            s.extend(vm.to_text(*vm.regs.add(c))?);
            vm.make_room(4 + s.len() / 8)?;
            let v = vm.new_string(&s);
            *vm.regs.add(a) = v;
            pc.add(1)
        }
        DefineField => {
            let o = r!(a);
            if !is_obj(o) {
                return Err(vm.type_error("a field on a value that is not an object"));
            }
            let atom = key_atom(vm, r!(b))?;
            vm.make_room(64)?;
            vm.define(*vm.regs.add(a), atom, 0, *vm.regs.add(c));
            pc.add(1)
        }
        PrivateField | PrivateGet | PrivateSet | PrivateHas => {
            // A private name is a symbol; its field is a hidden property
            // no reflection reads.
            let (o, key) = if op == PrivateSet {
                (r!(a), r!(b))
            } else if op == PrivateField {
                (r!(a), r!(b))
            } else {
                (r!(b), r!(c))
            };
            if !is_str(key) || kind_of(ptr(key)) != K_SYM {
                return Err(vm.leaves_out("a private name that is not a symbol"));
            }
            if !is_obj(o) {
                if op == PrivateHas {
                    return Err(vm.type_error("`in` on a value that is not an object"));
                }
                return Err(vm.type_error("a private member of a value that is not an object"));
            }
            let atom = vm.atom_of(key);
            let mut own = vm.own(o, atom);
            // A private method or accessor is the class's, not the record's.
            let inherited = own.is_none();
            if own.is_none() && op != PrivateField {
                // A private method or accessor is kept on the prototype or
                // the class that defined it.
                own = vm
                    .find(o, atom)
                    .map(|(_, slot, attrs, index)| (slot, attrs, index));
            }
            if let Some((slot, _, _)) = own.filter(|o| o.1 & A_ACCESSOR != 0) {
                let pair = *slot;
                if op == PrivateHas {
                    r!(a) = TRUE;
                    return Ok(pc.add(1));
                }
                if op == PrivateField {
                    return Err(vm.type_error("a private field defined twice"));
                }
                let getting = op == PrivateGet;
                let f = *ptr(pair).add(if getting { 2 } else { 3 });
                if f == UNDEF {
                    return Err(vm.type_error("a private accessor without that half"));
                }
                if getting {
                    let out = vm.call(f, r!(b), &[])?;
                    *vm.regs.add(a) = out;
                } else {
                    vm.call(f, r!(a), &[r!(c)])?;
                }
                return Ok(pc.add(1));
            }
            match op {
                PrivateField => {
                    if own.is_some() {
                        return Err(vm.type_error("a private field defined twice"));
                    }
                    vm.make_room(64)?;
                    vm.add(*vm.regs.add(a), atom, A_HIDDEN, *vm.regs.add(c));
                }
                PrivateGet => match own {
                    Some((slot, _, _)) => r!(a) = *slot,
                    None => return Err(vm.type_error("a private member the object lacks")),
                },
                PrivateSet => match own {
                    Some(_) if inherited => {
                        return Err(vm.type_error("storing to a private method"));
                    }
                    Some((slot, _, _)) => *slot = r!(c),
                    None => return Err(vm.type_error("a private member the object lacks")),
                },
                _ => r!(a) = boolean(own.is_some()),
            }
            pc.add(1)
        }
        ObjectFromSpread => {
            // `{...source, k: v...}`: the source's own enumerable data,
            // then the run of named values.
            vm.make_room(16)?;
            let o = vm.plain();
            *vm.regs.add(a) = o;
            crate::native::spread_into(vm, a, y)?;
            let keys = vm.lit_shapes[z].clone();
            let count = (*pc.add(2) >> 32) as usize;
            for (i, k) in keys.iter().enumerate().take(count) {
                vm.make_room(64)?;
                vm.define(*vm.regs.add(a), *k, 0, *vm.regs.add(d + i));
            }
            pc.add(3)
        }
        MaterializeIterator => {
            // An array stepped natively becomes an iterator only where
            // something outside the loop reads it.
            if is_kind(r!(y), K_ARR) && r!(z) == TRUE {
                let cursor = as_int(r!(d));
                let it = vm.array_iterator(r!(y), cursor, 0)?;
                *vm.regs.add(a) = it;
                return Ok(pc.add(3));
            }
            r!(a) = r!(y);
            pc.add(3)
        }
        TypedGlobal => {
            r!(a) = *pc.add(1);
            pc.add(2)
        }
        DeleteProp | DeleteElem => {
            let key = if op == DeleteProp {
                vm.atom_values[z]
            } else {
                r!(z)
            };
            let out = crate::reflect::delete(vm, r!(y), key)?;
            *vm.regs.add(a) = out;
            pc.add(3)
        }
        BigIntLiteral => {
            let v = crate::bigints::literal(vm, vm.atom_values[y])?;
            *vm.regs.add(a) = v;
            pc.add(3)
        }
        ArrayHole => {
            crate::helpers::array_hole(vm, a)?;
            pc.add(1)
        }
        NewModuleNamespace => {
            // A record with no prototype whose one hidden field lists the
            // exports' names and global slots; a read of an export misses
            // and is answered from the slot, so the binding stays live.
            let count = z;
            vm.make_room(16 + count)?;
            let pairs = vm.new_slots(count);
            std::ptr::copy_nonoverlapping(vm.regs.add(y), ptr(pairs).add(2), count);
            vm.scratch.push(pairs);
            let shape = vm.root_shape(NULL, K_OBJ, 1);
            let o = vm.new_object(shape);
            let pairs = vm.scratch.pop().unwrap();
            let atom = vm.atom(b"\0namespace");
            vm.add(o, atom, A_HIDDEN, pairs);
            *ptr(o) |= F_NAMESPACE << 40;
            *vm.regs.add(a) = o;
            pc.add(3)
        }
        RegExpGlobal => {
            r!(a) = vm.core_global(b"RegExp");
            pc.add(1)
        }
        RegExpLiteral => {
            let (p, f) = (vm.atom_values[y], vm.atom_values[z]);
            let re = crate::regexps::literal(vm, p, f)?;
            *vm.regs.add(a) = re;
            pc.add(3)
        }
        _ => {
            let text = format!("the instruction {op:?} is left out");
            return Err(vm.leaves_out(&text));
        }
    })
}
