//! `for await` and `yield*` in async functions: an async iterator record
//! is four slots (the iterator, its `next`, whether it finished, and
//! whether it keeps the async protocol); a sync iterator met where an
//! async one is wanted is wrapped as the async-from-sync iterator is.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}
unsafe fn bound(vm: &mut Vm, name: &[u8], this: V) -> V {
    let id = crate::native::carried(name);
    let a = vm.atom(name);
    let f = vm.native_perm(id, a);
    vm.scratch.push(this);
    let shape = vm.root_shape(vm.function_proto, K_BOUND, 0);
    let b = vm.alloc(5);
    *b = header(shape, K_BOUND, 0, 0);
    *b.add(1) = UNDEF;
    *b.add(2) = f;
    *b.add(3) = vm.scratch.pop().unwrap();
    *b.add(4) = UNDEF;
    obj(b)
}

/// `(value[, method])`: the value's `@@asyncIterator`, or its sync
/// iterator, as a record.
pub unsafe fn record(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let value = arg(args, argc, 0);
    let method = if argc > 1 {
        arg(args, argc, 1)
    } else {
        let symbol = vm.well_known(b"asyncIterator").unwrap();
        let a = vm.atom_of(symbol);
        vm.get(value, a)?
    };
    let at = vm.scratch.len();
    let out = (|| {
        // A sync iterator, held as itself (never an array's own index),
        // which the steps wrap.
        let (method, protocol) = if matches!(method, UNDEF | NULL) {
            (vm.get(*args, vm.iterator_atom)?, FALSE)
        } else {
            (method, TRUE)
        };
        let iterator = vm.call(method, *args, &[])?;
        if !is_obj(iterator) {
            return Err(vm.type_error("an async iterator that is not an object"));
        }
        vm.scratch.push(iterator);
        let next = vm.get(iterator, vm.next_atom)?;
        vm.scratch.push(next);
        vm.make_room(16)?;
        let r = vm.new_slots(4);
        *ptr(r).add(2) = vm.scratch[at];
        *ptr(r).add(3) = vm.scratch[at + 1];
        *ptr(r).add(4) = FALSE;
        *ptr(r).add(5) = protocol;
        Ok(r)
    })();
    vm.scratch.truncate(at);
    out
}
unsafe fn protocol_of(r: V) -> bool {
    is_kind(r, K_SLOTS) && *ptr(r).add(1) >= 4 && *ptr(r).add(5) == TRUE
}
/// `(record)`: whether the record keeps the async protocol.
pub unsafe fn protocol(_: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(protocol_of(arg(args, argc, 0))))
}
/// The record's next result object.
unsafe fn next_result(vm: &mut Vm, r: V) -> Run<V> {
    let iterator = *ptr(r).add(2);
    if is_kind(iterator, K_ARR) {
        let i = as_int(*ptr(r).add(3)) as usize;
        let done = i >= vm.array_len(iterator);
        let v = if done {
            UNDEF
        } else {
            *ptr(r).add(3) = int(i as i32 + 1);
            match vm.array_get(iterator, i) {
                HOLE => UNDEF,
                v => v,
            }
        };
        vm.scratch.push(v);
        let room = vm.make_room(16);
        let v = vm.scratch.pop().unwrap();
        room?;
        return Ok(crate::generator::result(vm, v, done));
    }
    vm.call(*ptr(r).add(3), iterator, &[])
}
/// `(record, wrap)`: the next result, or a promise of it for a sync
/// iterator wrapped.
pub unsafe fn next(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let r = arg(args, argc, 0);
    if arg(args, argc, 1) == TRUE && !protocol_of(r) {
        return from_sync(vm, r, false);
    }
    next_result(vm, r)
}
/// `(record, wrap)`: closes the iterator, answering its `return`'s result.
pub unsafe fn close(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let r = arg(args, argc, 0);
    if arg(args, argc, 1) == TRUE && !protocol_of(r) {
        return from_sync(vm, r, true);
    }
    let iterator = *ptr(r).add(2);
    if !is_kind(iterator, K_ARR) {
        let name = vm.atom(b"return");
        let method = vm.get(iterator, name)?;
        if !matches!(method, UNDEF | NULL) {
            return vm.call(method, *ptr(*args).add(2), &[]);
        }
    }
    vm.make_room(16)?;
    Ok(crate::generator::result(vm, UNDEF, true))
}
/// The async-from-sync step: the sync result's value awaited, answered as
/// a promise of `{ value, done }`; a rejected value closes the iterator
/// when the step was not its last.
unsafe fn from_sync(vm: &mut Vm, r: V, closing: bool) -> Run<V> {
    let at = vm.scratch.len();
    vm.scratch.push(r);
    vm.make_room(32)?;
    let p = vm.new_promise();
    vm.scratch.push(p);
    let step = (|| -> Run<()> {
        let r = vm.scratch[at];
        let result = if closing {
            let iterator = *ptr(r).add(2);
            let method = if is_kind(iterator, K_ARR) {
                UNDEF
            } else {
                let name = vm.atom(b"return");
                vm.get(iterator, name)?
            };
            if matches!(method, UNDEF | NULL) {
                vm.make_room(16)?;
                let done = crate::generator::result(vm, UNDEF, true);
                return vm.resolve_promise(vm.scratch[at + 1], done);
            }
            vm.call(method, *ptr(vm.scratch[at]).add(2), &[])?
        } else {
            next_result(vm, r)?
        };
        if !is_obj(result) {
            return Err(vm.type_error("an iterator result that is not an object"));
        }
        vm.scratch.push(result);
        let done = vm.get(result, vm.done_atom)?;
        let done = vm.truthy(done);
        let value = vm.get(vm.scratch[at + 2], vm.value_atom)?;
        let wrapped = vm.promise_of(value)?;
        vm.scratch.push(wrapped);
        vm.make_room(32)?;
        let ok = bound(vm, b"\0asyncFromSyncOk", boolean(done));
        vm.scratch.push(ok);
        let err = if !closing && !done {
            bound(vm, b"\0asyncFromSyncErr", vm.scratch[at])
        } else {
            UNDEF
        };
        let ok = vm.scratch.pop().unwrap();
        let wrapped = vm.scratch.pop().unwrap();
        vm.react(wrapped, ok, err, vm.scratch[at + 1], UNDEF)
    })();
    let p = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    match step {
        Ok(()) => Ok(p),
        Err(e) if vm.status == Status::Running => {
            vm.scratch.push(p);
            let settled = vm.settle(p, 2, e);
            let p = vm.scratch.pop().unwrap();
            settled.map(|_| p)
        }
        Err(e) => Err(e),
    }
}
/// The fulfilled value of a wrapped step: `this` is whether it was done.
pub unsafe fn from_sync_ok(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = arg(args, argc, 0);
    vm.scratch.push(v);
    let room = vm.make_room(16);
    let v = vm.scratch.pop().unwrap();
    room?;
    Ok(crate::generator::result(vm, v, this == TRUE))
}
/// A rejected value of a wrapped step: the sync iterator (`this`'s
/// record) is closed and the rejection passed on.
pub unsafe fn from_sync_err(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let reason = arg(args, argc, 0);
    let at = vm.scratch.len();
    vm.scratch.push(reason);
    let iterator = *ptr(this).add(2);
    if !is_kind(iterator, K_ARR) {
        let name = vm.atom(b"return");
        if let Ok(method) = vm.get(iterator, name) {
            if !matches!(method, UNDEF | NULL) {
                let _ = vm.call(method, iterator, &[]);
                if vm.status != Status::Running {
                    vm.scratch.truncate(at);
                    return Err(HOLE);
                }
            }
        }
    }
    let reason = vm.scratch[at];
    vm.scratch.truncate(at);
    Err(reason)
}
