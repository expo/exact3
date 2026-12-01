//! Async generators, on the helper protocol the compiler gives them
//! (`\0asyncGeneratorStart`, `\0await`, `\0yield`, `\0resumeKind`): a
//! generator with a flag and a queue of requests, each a kind, a value and
//! the promise its `next`, `return` or `throw` answered. A yield settles
//! the oldest request; an await suspends the generator with a reaction
//! that resumes it; its end settles the rest.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

/// The flag of an async generator's record.
pub const F_ASYNC_GEN: u64 = F_CLASS;
const RUNNING: i32 = 1;
const DONE: i32 = 2;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

impl Vm {
    pub unsafe fn is_async_gen(&self, g: V) -> bool {
        is_kind(g, K_GEN) && *ptr(g) & (F_ASYNC_GEN << 40) != 0
    }
    unsafe fn field_of(&mut self, o: V, name: &[u8]) -> *mut V {
        let atom = self.atom(name);
        self.own(o, atom).unwrap().0
    }
    /// The oldest request, taken off the queue.
    unsafe fn take_request(&mut self, g: V) -> Option<V> {
        let queue = *self.field_of(g, b"\0requests");
        if self.array_len(queue) == 0 {
            return None;
        }
        let head = self.array_get(queue, 0);
        let rows = ptr(*ptr(queue).add(2));
        let n = self.array_len(queue);
        std::ptr::copy(rows.add(3), rows.add(2), n - 1);
        *ptr(queue).add(3) = (n - 1) as u64;
        Some(head)
    }
    /// Settles the oldest request with `{value, done}` or a rejection.
    pub unsafe fn settle_request(&mut self, g: V, value: V, done: bool, rejected: bool) -> Run<()> {
        let at = self.scratch.len();
        self.scratch.extend_from_slice(&[g, value]);
        let made = self.make_room(32);
        let out = made.and_then(|_| {
            let Some(request) = self.take_request(self.scratch[at]) else {
                return Ok(());
            };
            let p = self.array_get(request, 2);
            if rejected {
                self.settle(p, 2, self.scratch[at + 1])
            } else {
                self.scratch.push(p);
                let r = crate::generator::result(self, self.scratch[at + 1], done);
                let p = self.scratch.pop().unwrap();
                self.resolve_promise(p, r)
            }
        });
        self.scratch.truncate(at);
        out
    }
    /// At its end every waiting request is answered done.
    pub unsafe fn finish_requests(&mut self, g: V) -> Run<()> {
        self.scratch.push(g);
        let mut out = Ok(());
        while out.is_ok() {
            let g = *self.scratch.last().unwrap();
            let queue = *self.field_of(g, b"\0requests");
            if self.array_len(queue) == 0 {
                break;
            }
            let request = self.array_get(queue, 0);
            let kind = as_int(self.array_get(request, 0));
            let value = self.array_get(request, 1);
            out = if kind == 2 {
                self.settle_request(g, value, true, true)
            } else {
                self.settle_request(g, if kind == 1 { value } else { UNDEF }, true, false)
            };
        }
        self.scratch.pop();
        out
    }
    /// Runs requests while the generator is suspended at a yield.
    pub unsafe fn run_requests(&mut self, g: V) -> Run<()> {
        let at = self.scratch.len();
        self.scratch.push(g);
        let out = (|| -> Run<()> {
            loop {
                let g = self.scratch[at];
                if *self.field_of(g, b"\0awaiting") == TRUE {
                    return Ok(());
                }
                let state = as_int(*ptr(g).add(crate::generator::GEN_STATE));
                if state == RUNNING {
                    return Ok(());
                }
                let queue = *self.field_of(g, b"\0requests");
                if self.array_len(queue) == 0 {
                    return Ok(());
                }
                if state == DONE {
                    return self.finish_requests(g);
                }
                let request = self.array_get(queue, 0);
                let kind = as_int(self.array_get(request, 0));
                if state == crate::generator::FRESH && kind != 0 {
                    // `return` or `throw` before the body starts completes it.
                    *ptr(g).add(crate::generator::GEN_STATE) = int(DONE);
                    return self.finish_requests(g);
                }
                let value = self.array_get(request, 1);
                let id = match kind {
                    0 => crate::native::N_GENERATOR_NEXT,
                    1 => crate::native::N_GENERATOR_RETURN,
                    _ => crate::native::N_GENERATOR_THROW,
                };
                let f = self.native_values[id];
                self.call(f, g, &[value])?;
            }
        })();
        self.scratch.truncate(at);
        out
    }
}

/// `\0asyncGeneratorStart`: the frame becomes a suspended async generator.
pub unsafe fn start(vm: &mut Vm, dst: *mut V, ret: *mut u64) -> Run<*mut u64> {
    vm.make_room(64)?;
    let caller_dst = (*vm.fp).dst;
    let next = crate::generator::start(vm, dst, None, ret)?;
    let g = *caller_dst;
    vm.scratch.push(g);
    let queue = vm.new_array(0);
    let g = *vm.scratch.last().unwrap();
    let (q, w) = (vm.atom(b"\0requests"), vm.atom(b"\0awaiting"));
    vm.add(g, q, A_HIDDEN, queue);
    vm.add(g, w, A_HIDDEN, FALSE);
    let g = vm.scratch.pop().unwrap();
    *ptr(g) |= F_ASYNC_GEN << 40;
    // An async generator function's prototype is under the realm's.
    let proto = vm.proto_of(g);
    if proto == vm.generator_proto {
        let p = vm.collection_proto(b"AsyncGenerator");
        vm.set_proto(g, p);
    }
    Ok(next)
}
/// `\0await` in an async generator: suspend until the value settles.
pub unsafe fn await_helper(
    vm: &mut Vm,
    dst: *mut V,
    args: *mut V,
    argc: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    if (*vm.fp).ret_pc == vm.gen_fix {
        let g = (*vm.fp.sub(1)).closure;
        if let Some(p) = vm.async_promise(g) {
            // An async function on the helper protocol (a module's body
            // with top-level await): it suspends answering its promise, and
            // resumes when the awaited value settles.
            let at = vm.scratch.len();
            vm.scratch.extend_from_slice(&[g, p]);
            let out = (|| -> Run<()> {
                let q = vm.promise_of(arg(args, argc, 0))?;
                vm.react(q, UNDEF, UNDEF, UNDEF, vm.scratch[at])
            })();
            let p = vm.scratch[at + 1];
            vm.scratch.truncate(at);
            out?;
            let at = vm.scratch.len();
            vm.scratch.extend_from_slice(&[p, TRUE]);
            let from = vm.scratch.as_mut_ptr().add(at);
            let next = crate::generator::suspend(vm, dst, None, from, 2, ret);
            vm.scratch.truncate(at);
            return next;
        }
    }
    if (*vm.fp).ret_pc != vm.gen_fix || !vm.is_async_gen((*vm.fp.sub(1)).closure) {
        return Err(vm.leaves_out("an await outside an async generator's frame is left out"));
    }
    let g = (*vm.fp.sub(1)).closure;
    let at = vm.scratch.len();
    vm.scratch.push(g);
    let out = (|| -> Run<()> {
        let q = vm.promise_of(arg(args, argc, 0))?;
        vm.react(q, UNDEF, UNDEF, UNDEF, vm.scratch[at])?;
        *vm.field_of(vm.scratch[at], b"\0awaiting") = TRUE;
        Ok(())
    })();
    vm.scratch.truncate(at);
    out?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[UNDEF, TRUE]);
    let from = vm.scratch.as_mut_ptr().add(at);
    let next = crate::generator::suspend(vm, dst, None, from, 2, ret);
    vm.scratch.truncate(at);
    next
}
/// `\0yield` in an async generator: the oldest request is answered.
pub unsafe fn before_yield(vm: &mut Vm, args: *mut V, argc: usize) -> Run<()> {
    let g = (*vm.fp.sub(1)).closure;
    let v = arg(args, argc, 0);
    if vm.is_promise(v) {
        return Err(vm.leaves_out("yielding a promise from an async generator is left out"));
    }
    vm.settle_request(g, v, false, false)
}
/// `next`, `return` and `throw` of an async generator: a request queued
/// and its promise answered.
unsafe fn request(vm: &mut Vm, this: V, args: *mut V, argc: usize, kind: i32) -> Run<V> {
    vm.make_room(48)?;
    let p = vm.new_promise();
    if !vm.is_async_gen(this) {
        vm.scratch.push(p);
        let e = vm.type_error("an async generator method on a value that is not one");
        let p = vm.scratch.pop().unwrap();
        vm.settle(p, 2, e)?;
        return Ok(p);
    }
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[this, p]);
    let r = vm.array_from(&[int(kind), arg(args, argc, 0), vm.scratch[at + 1]]);
    let queue = *vm.field_of(vm.scratch[at], b"\0requests");
    vm.array_push(queue, r);
    let out = vm.run_requests(vm.scratch[at]);
    let p = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    out.map(|_| p)
}
pub unsafe fn next(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    request(vm, this, args, argc, 0)
}
pub unsafe fn return_(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    request(vm, this, args, argc, 1)
}
pub unsafe fn throw(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    request(vm, this, args, argc, 2)
}
