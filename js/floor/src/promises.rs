//! Promises, the microtask queue and async functions. A promise is a record
//! under the realm's promise prototype holding its state, its value and its
//! pending reactions; a settled promise's reactions become jobs, run in
//! order when an export call's own work is done. An async function is a
//! generator the floor drives itself: `\0asyncStart` makes the running
//! frame one and runs it on, `await` suspends it with a reaction that
//! resumes it, and its return or its throw settles its promise.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

const PENDING: i32 = 0;
const FULFILLED: i32 = 1;
const REJECTED: i32 = 2;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}
unsafe fn callable(v: V) -> bool {
    is_obj(v) && matches!(kind_of(ptr(v)), K_FUN | K_NATIVE | K_BOUND)
}

impl Vm {
    unsafe fn hidden(&mut self, o: V, name: &[u8]) -> Option<*mut V> {
        let atom = self.atom(name);
        if !is_obj(o) {
            return None;
        }
        self.own(o, atom).map(|(slot, _, _)| slot)
    }
    pub unsafe fn is_promise(&mut self, v: V) -> bool {
        is_kind(v, K_OBJ) && self.hidden(v, b"\0promiseState").is_some()
    }
    /// A pending promise, in room the caller has made.
    pub unsafe fn new_promise(&mut self) -> V {
        let proto = self.collection_proto(b"Promise");
        let shape = self.root_shape(proto, K_OBJ, 4);
        let o = self.new_object(shape);
        for (name, v) in [
            (&b"\0promiseState"[..], int(PENDING)),
            (b"\0promiseValue", UNDEF),
            (b"\0promiseReactions", UNDEF),
        ] {
            let atom = self.atom(name);
            self.add(o, atom, A_HIDDEN, v);
        }
        o
    }
    unsafe fn enqueue(&mut self, job: [V; 4]) {
        let j = self.new_slots(4);
        std::ptr::copy_nonoverlapping(job.as_ptr(), ptr(j).add(2), 4);
        self.jobs.push(j);
    }
    /// Settles a pending promise; its reactions become jobs.
    pub unsafe fn settle(&mut self, p: V, state: i32, value: V) -> Run<()> {
        let Some(slot) = self.hidden(p, b"\0promiseState") else {
            return Ok(());
        };
        if as_int(*slot) != PENDING {
            return Ok(());
        }
        let at = self.scratch.len();
        self.scratch.extend_from_slice(&[p, value]);
        let made = self.make_room(32);
        let (p, value) = (self.scratch[at], self.scratch[at + 1]);
        self.scratch.truncate(at);
        made?;
        *self.hidden(p, b"\0promiseState").unwrap() = int(state);
        *self.hidden(p, b"\0promiseValue").unwrap() = value;
        let reactions = *self.hidden(p, b"\0promiseReactions").unwrap();
        *self.hidden(p, b"\0promiseReactions").unwrap() = UNDEF;
        if is_kind(reactions, K_ARR) {
            let at = self.scratch.len();
            self.scratch.extend_from_slice(&[reactions, value]);
            let n = self.array_len(reactions);
            let made = self.make_room(16 + 8 * n);
            if made.is_ok() {
                for i in 0..n {
                    let r = self.array_get(self.scratch[at], i);
                    self.enqueue([int(0), r, int(state), self.scratch[at + 1]]);
                }
            }
            self.scratch.truncate(at);
            made?;
        }
        Ok(())
    }
    /// Resolves a promise with a value: a thenable is followed by a job.
    pub unsafe fn resolve_promise(&mut self, p: V, value: V) -> Run<()> {
        if p == value {
            let e = self.type_error("a promise resolved with itself");
            return self.settle(p, REJECTED, e);
        }
        if is_obj(value) {
            let at = self.scratch.len();
            self.scratch.extend_from_slice(&[p, value]);
            let then_atom = self.atom(b"then");
            let then = self.get(value, then_atom);
            let (p, value) = (self.scratch[at], self.scratch[at + 1]);
            self.scratch.truncate(at);
            let then = match then {
                Ok(t) => t,
                Err(e) if self.status == Status::Running => return self.settle(p, REJECTED, e),
                Err(e) => return Err(e),
            };
            if callable(then) {
                let at = self.scratch.len();
                self.scratch.extend_from_slice(&[p, value, then]);
                let made = self.make_room(16);
                let job = [
                    int(1),
                    self.scratch[at],
                    self.scratch[at + 1],
                    self.scratch[at + 2],
                ];
                self.scratch.truncate(at);
                made?;
                self.enqueue(job);
                return Ok(());
            }
        }
        self.settle(p, FULFILLED, value)
    }
    /// Adds a reaction: handlers, the promise their result resolves, and
    /// an async function to resume instead.
    pub unsafe fn react(&mut self, p: V, ok: V, err: V, derived: V, resume: V) -> Run<()> {
        let at = self.scratch.len();
        self.scratch
            .extend_from_slice(&[p, ok, err, derived, resume]);
        let made = self.make_room(32);
        let r = self.new_slots(4);
        std::ptr::copy_nonoverlapping(self.scratch.as_ptr().add(at + 1), ptr(r).add(2), 4);
        let p = self.scratch[at];
        self.scratch.truncate(at);
        made?;
        let state = as_int(*self.hidden(p, b"\0promiseState").unwrap());
        if state == PENDING {
            let slot = self.hidden(p, b"\0promiseReactions").unwrap();
            if *slot == UNDEF {
                self.scratch.push(r);
                let list = self.new_array(0);
                let r = self.scratch.pop().unwrap();
                *self.hidden(p, b"\0promiseReactions").unwrap() = list;
                self.array_push(list, r);
            } else {
                self.array_push(*slot, r);
            }
        } else {
            let value = *self.hidden(p, b"\0promiseValue").unwrap();
            self.enqueue([int(0), r, int(state), value]);
        }
        Ok(())
    }
    /// The promise `await v` waits on.
    pub unsafe fn promise_of(&mut self, v: V) -> Run<V> {
        if self.is_promise(v) {
            return Ok(v);
        }
        self.scratch.push(v);
        let made = self.make_room(32);
        let p = self.new_promise();
        let v = self.scratch.pop().unwrap();
        made?;
        self.scratch.push(p);
        let out = self.resolve_promise(p, v);
        let p = self.scratch.pop().unwrap();
        out.map(|_| p)
    }
    /// A resolving function of `p`: a bound native.
    unsafe fn resolver(&mut self, p: V, reject: bool) -> V {
        let name: &[u8] = if reject {
            b"\0promiseRejectFn"
        } else {
            b"\0promiseResolveFn"
        };
        let id = crate::native::carried(name);
        let atom = self.atom(name);
        let f = self.native_perm(id, atom);
        let shape = self.root_shape(self.function_proto, K_BOUND, 0);
        let b = self.alloc(5);
        *b = header(shape, K_BOUND, 0, 0);
        *b.add(1) = UNDEF;
        *b.add(2) = f;
        *b.add(3) = p;
        *b.add(4) = UNDEF;
        obj(b)
    }
    /// Runs the queued jobs in order until none is left.
    /// Runs the queued jobs in order. A job that throws where no promise
    /// takes the throw ends the drain with it, as `js/vm`'s does; a
    /// microtask's throw is reported once the queue is empty, the first.
    pub unsafe fn drain(&mut self) -> Run<()> {
        let mut i = 0;
        let first = self.scratch.len();
        let mut failed = false;
        while i < self.jobs.len() {
            let job = self.jobs[i];
            i += 1;
            let at = self.scratch.len();
            self.scratch.push(job);
            let task = as_int(*ptr(job).add(2)) > 1;
            let out = self.run_job(at);
            self.scratch.truncate(at);
            match out {
                Err(e) if task && self.status == Status::Running => {
                    if !failed {
                        failed = true;
                        self.scratch.push(e);
                    }
                }
                Err(e) => {
                    self.scratch.truncate(first);
                    return Err(e);
                }
                Ok(()) => {}
            }
            if i > 4096 && i * 2 > self.jobs.len() {
                self.jobs.drain(..i);
                i = 0;
            }
        }
        self.jobs.clear();
        if failed {
            let e = self.scratch[first];
            self.scratch.truncate(first);
            return Err(e);
        }
        Ok(())
    }
    unsafe fn run_job(&mut self, at: usize) -> Run<()> {
        let field = |vm: &Vm, k: usize| *ptr(vm.scratch[at]).add(2 + k);
        let kind = as_int(field(self, 0));
        match kind {
            0 => {
                let reaction = field(self, 1);
                let state = as_int(field(self, 2));
                let value = field(self, 3);
                let r = |vm: &Vm, k: usize| *ptr(*ptr(vm.scratch[at]).add(3)).add(2 + k);
                let _ = reaction;
                let resume = r(self, 3);
                if resume != UNDEF {
                    let id = if state == FULFILLED {
                        crate::native::N_GENERATOR_NEXT
                    } else {
                        crate::native::N_GENERATOR_THROW
                    };
                    let f = self.native_values[id];
                    if self.is_async_gen(resume) {
                        let atom = self.atom(b"\0awaiting");
                        *self.own(resume, atom).unwrap().0 = FALSE;
                        self.scratch.push(resume);
                        let out = self.call(f, resume, &[value]);
                        let g = self.scratch.pop().unwrap();
                        out?;
                        return self.run_requests(g);
                    }
                    return self.call(f, resume, &[value]).map(|_| ());
                }
                let handler = r(self, if state == FULFILLED { 0 } else { 1 });
                let derived = r(self, 2);
                if !callable(handler) {
                    if derived == UNDEF {
                        return Ok(());
                    }
                    return if state == FULFILLED {
                        self.resolve_promise(derived, value)
                    } else {
                        self.settle(derived, REJECTED, value)
                    };
                }
                let out = self.call(handler, UNDEF, &[value]);
                let derived = r(self, 2);
                match out {
                    Ok(v) if derived != UNDEF => self.resolve_promise(derived, v),
                    Ok(_) => Ok(()),
                    Err(e) if self.status == Status::Running && derived != UNDEF => {
                        self.settle(derived, REJECTED, e)
                    }
                    Err(e) => Err(e),
                }
            }
            1 => {
                // A thenable: its `then`, given the promise's resolvers.
                self.make_room(32)?;
                let p = field(self, 1);
                let ok = self.resolver(p, false);
                self.scratch.push(ok);
                let p = field(self, 1);
                let err = self.resolver(p, true);
                let ok = self.scratch.pop().unwrap();
                let out = self.call(field(self, 3), field(self, 2), &[ok, err]);
                match out {
                    Ok(_) => Ok(()),
                    Err(e) if self.status == Status::Running => {
                        let p = field(self, 1);
                        self.settle(p, REJECTED, e)
                    }
                    Err(e) => Err(e),
                }
            }
            _ => {
                let f = field(self, 1);
                self.call(f, UNDEF, &[]).map(|_| ())
            }
        }
    }
    /// The promise of an async function's generator, if it is one.
    pub unsafe fn async_promise(&mut self, g: V) -> Option<V> {
        // An async function's generator carries a header flag, so an
        // ordinary generator's completion pays one test.
        if !is_kind(g, K_GEN) || *ptr(g) & (F_ASYNC << 40) == 0 {
            return None;
        }
        self.hidden(g, b"\0asyncPromise").map(|s| *s)
    }
}

/// `new Promise(executor)`.
pub unsafe fn construct_promise(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    if !callable(arg(args, argc, 0)) {
        return Err(vm.type_error("a promise executor that is not a function"));
    }
    vm.make_room(64)?;
    let p = vm.new_promise();
    let at = vm.scratch.len();
    vm.scratch.push(p);
    let ok = vm.resolver(p, false);
    vm.scratch.push(ok);
    let err = vm.resolver(vm.scratch[at], true);
    vm.scratch.push(err);
    let out = vm.call(
        arg(args, argc, 0),
        UNDEF,
        &[vm.scratch[at + 1], vm.scratch[at + 2]],
    );
    let p = vm.scratch[at];
    vm.scratch.truncate(at);
    match out {
        Ok(_) => Ok(p),
        Err(e) if vm.status == Status::Running => {
            vm.scratch.push(p);
            let s = vm.settle(p, REJECTED, e);
            let p = vm.scratch.pop().unwrap();
            s.map(|_| p)
        }
        Err(e) => Err(e),
    }
}
/// A resolving function, called with its promise as the receiver.
pub unsafe fn resolve_fn(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    vm.resolve_promise(this, arg(args, argc, 0)).map(|_| UNDEF)
}
pub unsafe fn reject_fn(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    vm.settle(this, REJECTED, arg(args, argc, 0)).map(|_| UNDEF)
}
/// `Promise.resolve(v)`.
/// The receiver of `Promise.resolve` and `reject`: an object, and the
/// realm's `Promise` (another constructor's capability is left out).
unsafe fn promise_receiver(vm: &mut Vm, this: V) -> Run<()> {
    if !is_obj(this) {
        return Err(vm.type_error("Promise.resolve or reject of a receiver that is not an object"));
    }
    if !vm.is_builtin_named(this, b"Promise") {
        return Err(vm.leaves_out("Promise.resolve or reject of another constructor is left out"));
    }
    Ok(())
}
pub unsafe fn promise_resolve(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    promise_receiver(vm, this)?;
    vm.promise_of(arg(args, argc, 0))
}
/// `Promise.reject(r)`.
pub unsafe fn promise_reject(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    promise_receiver(vm, this)?;
    vm.make_room(32)?;
    let p = vm.new_promise();
    vm.scratch.push(p);
    let out = vm.settle(p, REJECTED, arg(args, argc, 0));
    let p = vm.scratch.pop().unwrap();
    out.map(|_| p)
}
/// `p.then(onFulfilled, onRejected)`.
pub unsafe fn then(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !vm.is_promise(this) {
        return Err(vm.leaves_out("then of a value that is not the floor's promise"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let made = vm.make_room(32);
    let derived = vm.new_promise();
    vm.scratch.push(derived);
    let out = made.and_then(|_| {
        vm.react(
            vm.scratch[at],
            arg(args, argc, 0),
            arg(args, argc, 1),
            vm.scratch[at + 1],
            UNDEF,
        )
    });
    let derived = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    out.map(|_| derived)
}
/// `p.catch(onRejected)`.
pub unsafe fn catch(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[UNDEF, arg(args, argc, 0)]);
    let from = vm.scratch.as_mut_ptr().add(at);
    let out = then(vm, this, from, 2);
    vm.scratch.truncate(at);
    out
}
/// `queueMicrotask(f)`.
pub unsafe fn queue_microtask(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    if !callable(arg(args, argc, 0)) {
        return Err(vm.type_error("a microtask that is not a function"));
    }
    vm.make_room(16)?;
    vm.enqueue([int(2), arg(args, argc, 0), UNDEF, UNDEF]);
    Ok(UNDEF)
}

/// `\0asyncStart`: the running frame becomes a generator, suspended just
/// after this call, with a promise; it runs on at once, and the caller is
/// answered the promise at its first await or at its end.
pub unsafe fn async_start(vm: &mut Vm, dst: *mut V, ret: *mut u64) -> Run<*mut u64> {
    vm.make_room(64)?;
    let p = vm.new_promise();
    vm.scratch.push(p);
    let (caller_dst, caller_ret) = ((*vm.fp).dst, (*vm.fp).ret_pc);
    let after = (*caller_ret.sub(1) >> 32) as u32;
    let fuel = vm.fuel;
    let next = crate::generator::start(vm, dst, None, ret);
    // The caller's block is not entered yet: its charge comes back.
    if vm.block_fuel && vm.fuel == fuel - after as i64 {
        vm.fuel = fuel;
    }
    let p = vm.scratch.pop().unwrap();
    next?;
    let g = *caller_dst;
    vm.scratch.push(g);
    let atom = vm.atom(b"\0asyncPromise");
    vm.add(g, atom, A_HIDDEN, p);
    let g = vm.scratch.pop().unwrap();
    *ptr(g) |= F_ASYNC << 40;
    let mut sent = [UNDEF];
    crate::generator::resume(vm, caller_dst, g, sent.as_mut_ptr(), 1, caller_ret, 0)
}

/// `await`: the generator suspends, answering its promise to whoever
/// resumed it, and resumes when the awaited promise settles.
pub unsafe fn await_at(
    vm: &mut Vm,
    received: usize,
    mode: usize,
    value: usize,
    ret: *mut u64,
) -> Run<*mut u64> {
    if (*vm.fp).ret_pc != vm.gen_fix {
        return Err(vm.leaves_out("an await outside an async function's frame is left out"));
    }
    let g = (*vm.fp.sub(1)).closure;
    let Some(p) = vm.async_promise(g) else {
        return Err(vm.leaves_out("an await in an async generator is left out"));
    };
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[g, p]);
    let q = vm.promise_of(*vm.regs.add(value));
    let q = match q {
        Ok(q) => q,
        Err(e) => {
            vm.scratch.truncate(at);
            return Err(e);
        }
    };
    let out = vm.react(q, UNDEF, UNDEF, UNDEF, vm.scratch[at]);
    let p = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    out?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[p, TRUE]);
    let from = vm.scratch.as_mut_ptr().add(at);
    let regs = vm.regs;
    let next = crate::generator::suspend(vm, regs.add(received), Some(mode), from, 2, ret);
    vm.scratch.truncate(at);
    next
}
