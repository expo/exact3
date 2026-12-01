//! Iterator helpers: `Iterator.prototype`'s lazy `map`, `filter`, `take`,
//! `drop` and `flatMap`, each answering a helper record under
//! %IteratorHelperPrototype% whose `next` and `return` step the iterator it
//! wraps; the eager `reduce`, `toArray`, `forEach`, `some`, `every` and
//! `find`; `Iterator.from`; and the abstract `Iterator` constructor.
//!
//! A helper's state is hidden fields of its record: the iterator and its
//! `next`, the kind, the callback, a counter (the index passed to the
//! callback, or what `take` and `drop` have left), `flatMap`'s inner
//! iterator and its `next`, and whether it is done or running. Every value
//! a call may move is held among the scratch roots across the call.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

const MAP: i32 = 0;
const FILTER: i32 = 1;
const TAKE: i32 = 2;
const DROP: i32 = 3;
const FLAT_MAP: i32 = 4;

const FIELDS: [&[u8]; 8] = [
    b"\0helperIterator",
    b"\0helperNext",
    b"\0helperKind",
    b"\0helperFn",
    b"\0helperCount",
    b"\0helperInner",
    b"\0helperInnerNext",
    b"\0helperState",
];
const ITERATOR: usize = 0;
const NEXT: usize = 1;
const KIND: usize = 2;
const FN: usize = 3;
const COUNT: usize = 4;
const INNER: usize = 5;
const INNER_NEXT: usize = 6;
/// 0 suspended at its start, 1 suspended, 2 running, 3 done.
const STATE: usize = 7;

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
    /// %IteratorHelperPrototype%, under %IteratorPrototype%, made once;
    /// with `wrap`, %WrapForValidIteratorPrototype%, which has no tag.
    unsafe fn helper_proto(&mut self, wrap: bool) -> Run<V> {
        let key = self.atom(if wrap {
            &b"%WrapForValidIterator"[..]
        } else {
            b"%IteratorHelper"
        });
        if let Some(&(_, v)) = self.error_protos.iter().find(|e| e.0 == key) {
            return Ok(v);
        }
        self.make_room(64)?;
        let parent = self.collection_proto(b"Iterator");
        let shape = self.root_shape(parent, K_OBJ, 4);
        let o = self.new_object(shape);
        self.error_protos.push((key, o));
        let at = self.error_protos.len() - 1;
        for (name, member) in [
            (&b"next"[..], &b"iteratorHelper.next"[..]),
            (b"return", b"iteratorHelper.return"),
        ] {
            let a = self.atom(member);
            let f = self.native_perm(crate::native::carried(member), a);
            let k = self.atom(name);
            self.add(self.error_protos[at].1, k, A_HIDDEN, f);
        }
        if !wrap {
            let tag = self.atom(b"\0Symbol.toStringTag");
            let text = self.intern(b"Iterator Helper");
            self.add(self.error_protos[at].1, tag, A_HIDDEN | A_READONLY, text);
        }
        Ok(self.error_protos[at].1)
    }
    unsafe fn helper_field(&mut self, o: V, k: usize) -> *mut V {
        let a = self.atom(FIELDS[k]);
        self.own(o, a).unwrap().0
    }
    /// The step of an iterator `(iterator, next)`: `None` when done.
    unsafe fn step(&mut self, it: V, next: V) -> Run<Option<V>> {
        let r = self.call(next, it, &[])?;
        if !is_obj(r) {
            return Err(self.type_error("an iterator result that is not an object"));
        }
        self.scratch.push(r);
        let done = self.get(r, self.done_atom);
        let r = self.scratch.pop().unwrap();
        if self.truthy(done?) {
            return Ok(None);
        }
        self.get(r, self.value_atom).map(Some)
    }
    /// IteratorClose with a throw in progress: `return` is called, and its
    /// own outcome is dropped for the throw's.
    unsafe fn close_with(&mut self, it: V, thrown: V) -> V {
        if self.status != crate::heap::Status::Running {
            return thrown;
        }
        let at = self.scratch.len();
        self.scratch.extend_from_slice(&[it, thrown]);
        let ret = self.atom(b"return");
        if let Ok(f) = self.get(it, ret) {
            if callable(f) {
                let _ = self.call(f, self.scratch[at], &[]);
            }
        }
        let thrown = self.scratch[at + 1];
        if self.status == crate::heap::Status::Running {
            self.scratch.truncate(at);
            return thrown;
        }
        self.scratch.truncate(at);
        HOLE
    }
    /// IteratorClose on a normal completion: `return`'s throw is the
    /// completion, as is a `return` that answers no object.
    unsafe fn close(&mut self, it: V) -> Run<()> {
        let at = self.scratch.len();
        self.scratch.push(it);
        let ret = self.atom(b"return");
        let f = self.get(it, ret);
        let out = f.and_then(|f| {
            if f == UNDEF || f == NULL {
                return Ok(());
            }
            let r = self.call(f, self.scratch[at], &[])?;
            if is_obj(r) {
                Ok(())
            } else {
                Err(self.type_error("an iterator's return answered no object"))
            }
        });
        self.scratch.truncate(at);
        out
    }
    /// GetIteratorDirect: the receiver and its `next`.
    unsafe fn direct(&mut self, this: V, what: &str) -> Run<(V, V)> {
        if !is_obj(this) {
            return Err(self.type_error(&format!("{what} of a value that is not an object")));
        }
        self.scratch.push(this);
        let next = self.get(this, self.next_atom);
        let this = self.scratch.pop().unwrap();
        Ok((this, next?))
    }
}

/// `Iterator.prototype.map`, `filter`, `take`, `drop`, `flatMap`: the
/// receiver checked, the argument checked (closing the receiver on a
/// failure), then a helper record suspended at its start.
unsafe fn lazy(vm: &mut Vm, this: V, args: *mut V, argc: usize, kind: i32) -> Run<V> {
    if !is_obj(this) {
        return Err(vm.type_error("an iterator helper of a value that is not an object"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let out = (|| -> Run<V> {
        let mut count = 0.0;
        let f = arg(args, argc, 0);
        if kind == TAKE || kind == DROP {
            let n = match vm.to_number(f) {
                Ok(n) => n,
                Err(e) => return Err(vm.close_with(vm.scratch[at], e)),
            };
            if n.is_nan() {
                let e = vm.type_error("RangeError: a limit that is not a number");
                return Err(vm.close_with(vm.scratch[at], e));
            }
            let n = n.trunc();
            if n < 0.0 {
                let e = vm.type_error("RangeError: a negative limit");
                return Err(vm.close_with(vm.scratch[at], e));
            }
            count = n;
        } else if !callable(f) {
            let e = vm.type_error("an iterator helper's callback that is not a function");
            return Err(vm.close_with(vm.scratch[at], e));
        }
        let (it, next) = vm.direct(vm.scratch[at], "an iterator helper")?;
        vm.scratch.extend_from_slice(&[it, next]);
        let proto = vm.helper_proto(false)?;
        vm.scratch.push(proto);
        vm.make_room(64)?;
        let proto = vm.scratch.pop().unwrap();
        let shape = vm.root_shape(proto, K_OBJ, 8);
        let o = vm.new_object(shape);
        let values = [
            vm.scratch[at + 1],
            vm.scratch[at + 2],
            int(kind),
            if kind == TAKE || kind == DROP {
                UNDEF
            } else {
                arg(args, argc, 0)
            },
            num(count),
            UNDEF,
            UNDEF,
            int(0),
        ];
        for (k, v) in values.into_iter().enumerate() {
            let a = vm.atom(FIELDS[k]);
            vm.add(o, a, A_HIDDEN, v);
        }
        Ok(o)
    })();
    vm.scratch.truncate(at);
    out
}
pub unsafe fn map(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    lazy(vm, this, args, argc, MAP)
}
pub unsafe fn filter(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    lazy(vm, this, args, argc, FILTER)
}
pub unsafe fn take(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    lazy(vm, this, args, argc, TAKE)
}
pub unsafe fn drop(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    lazy(vm, this, args, argc, DROP)
}
pub unsafe fn flat_map(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    lazy(vm, this, args, argc, FLAT_MAP)
}

/// The helper record a `next` or `return` was called on.
unsafe fn helper(vm: &mut Vm, this: V) -> Run<V> {
    let a = vm.atom(FIELDS[KIND]);
    if is_kind(this, K_OBJ) && vm.own(this, a).is_some() {
        Ok(this)
    } else {
        Err(vm.type_error("an iterator helper method of a value that is not one"))
    }
}

/// %IteratorHelperPrototype%.next: the next value the helper answers.
pub unsafe fn helper_next(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let h = helper(vm, this)?;
    match as_int(*vm.helper_field(h, STATE)) {
        2 => return Err(vm.type_error("the iterator helper is already running")),
        3 => {
            vm.make_room(8)?;
            return Ok(crate::generator::result(vm, UNDEF, true));
        }
        _ => {}
    }
    *vm.helper_field(h, STATE) = int(2);
    let at = vm.scratch.len();
    vm.scratch.push(h);
    let out = advance(vm, at);
    let h = vm.scratch[at];
    vm.scratch.truncate(at);
    let state = vm.helper_field(h, STATE);
    if as_int(*state) == 2 {
        *state = int(if matches!(out, Ok(Some(_))) { 1 } else { 3 });
    }
    let value = out?;
    vm.scratch.push(value.unwrap_or(UNDEF));
    let room = vm.make_room(8);
    let v = vm.scratch.pop().unwrap();
    room?;
    Ok(crate::generator::result(vm, v, value.is_none()))
}

/// The helper at `scratch[at]` one step on: its value, or `None` when the
/// iterator it wraps is done. A callback's throw closes that iterator.
unsafe fn advance(vm: &mut Vm, at: usize) -> Run<Option<V>> {
    let h = vm.scratch[at];
    let kind = as_int(*vm.helper_field(h, KIND));
    loop {
        vm.visit(1)?;
        let h = vm.scratch[at];
        if kind == FLAT_MAP && *vm.helper_field(h, INNER) != UNDEF {
            let (inner, inner_next) = (*vm.helper_field(h, INNER), *vm.helper_field(h, INNER_NEXT));
            match vm.step(inner, inner_next) {
                Ok(Some(v)) => return Ok(Some(v)),
                Ok(None) => {
                    let h = vm.scratch[at];
                    *vm.helper_field(h, INNER) = UNDEF;
                    continue;
                }
                Err(e) => {
                    let it = *vm.helper_field(vm.scratch[at], ITERATOR);
                    return Err(vm.close_with(it, e));
                }
            }
        }
        let h = vm.scratch[at];
        let count = to_f64(*vm.helper_field(h, COUNT));
        if kind == TAKE {
            if count <= 0.0 {
                let it = *vm.helper_field(h, ITERATOR);
                vm.close(it)?;
                return Ok(None);
            }
            if count.is_finite() {
                *vm.helper_field(h, COUNT) = num(count - 1.0);
            }
        }
        if kind == DROP && count > 0.0 {
            let (it, next) = (*vm.helper_field(h, ITERATOR), *vm.helper_field(h, NEXT));
            if vm.step(it, next)?.is_none() {
                return Ok(None);
            }
            let h = vm.scratch[at];
            *vm.helper_field(h, COUNT) = num(count - 1.0);
            continue;
        }
        let h = vm.scratch[at];
        let (it, next) = (*vm.helper_field(h, ITERATOR), *vm.helper_field(h, NEXT));
        let Some(value) = vm.step(it, next)? else {
            return Ok(None);
        };
        if kind == TAKE || kind == DROP {
            return Ok(Some(value));
        }
        let h = vm.scratch[at];
        let index = *vm.helper_field(h, COUNT);
        *vm.helper_field(h, COUNT) = num(to_f64(index) + 1.0);
        let f = *vm.helper_field(h, FN);
        if f == UNDEF {
            // A wrapped iterator (`Iterator.from`) answers its values.
            return Ok(Some(value));
        }
        vm.scratch.push(value);
        let r = vm.call(f, UNDEF, &[value, index]);
        let value = vm.scratch.pop().unwrap();
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                let it = *vm.helper_field(vm.scratch[at], ITERATOR);
                return Err(vm.close_with(it, e));
            }
        };
        match kind {
            MAP => return Ok(Some(r)),
            FILTER => {
                if vm.truthy(r) {
                    return Ok(Some(value));
                }
            }
            _ => {
                // GetIteratorFlattenable(r, reject-strings).
                let got = flattenable(vm, r, false);
                let (inner, inner_next) = match got {
                    Ok(x) => x,
                    Err(e) => {
                        let it = *vm.helper_field(vm.scratch[at], ITERATOR);
                        return Err(vm.close_with(it, e));
                    }
                };
                let h = vm.scratch[at];
                *vm.helper_field(h, INNER) = inner;
                *vm.helper_field(h, INNER_NEXT) = inner_next;
            }
        }
    }
}

/// GetIteratorFlattenable: an object's iterator, or the object itself
/// where it has no `Symbol.iterator`; a string only where `strings`.
unsafe fn flattenable(vm: &mut Vm, v: V, strings: bool) -> Run<(V, V)> {
    let text = is_str(v) && kind_of(ptr(v)) == K_STR;
    if !is_obj(v) && !(strings && text) {
        return Err(vm.type_error("a value to flatten that is not an object"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(v);
    let out = (|| -> Run<(V, V)> {
        let method = vm.get(vm.scratch[at], vm.iterator_atom)?;
        let it = if method == UNDEF || method == NULL {
            vm.scratch[at]
        } else {
            vm.call(method, vm.scratch[at], &[])?
        };
        if !is_obj(it) {
            return Err(vm.type_error("an iterator that is not an object"));
        }
        vm.scratch.push(it);
        let next = vm.get(it, vm.next_atom);
        let it = vm.scratch.pop().unwrap();
        Ok((it, next?))
    })();
    vm.scratch.truncate(at);
    out
}

/// %IteratorHelperPrototype%.return: the helper is done; the iterator it
/// wraps (and `flatMap`'s inner one) is closed unless it already was.
pub unsafe fn helper_return(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let h = helper(vm, this)?;
    let state = as_int(*vm.helper_field(h, STATE));
    if state == 2 {
        return Err(vm.type_error("the iterator helper is already running"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(h);
    let out = (|| -> Run<()> {
        if state == 3 {
            return Ok(());
        }
        *vm.helper_field(vm.scratch[at], STATE) = int(3);
        let inner = *vm.helper_field(vm.scratch[at], INNER);
        if inner != UNDEF {
            if let Err(e) = vm.close(inner) {
                let it = *vm.helper_field(vm.scratch[at], ITERATOR);
                return Err(vm.close_with(it, e));
            }
        }
        let it = *vm.helper_field(vm.scratch[at], ITERATOR);
        vm.close(it)
    })();
    vm.scratch.truncate(at);
    out?;
    vm.make_room(8)?;
    Ok(crate::generator::result(vm, UNDEF, true))
}

/// The eager methods: `reduce`, `toArray`, `forEach`, `some`, `every`,
/// `find`, by `kind` 0 to 5.
unsafe fn eager(vm: &mut Vm, this: V, args: *mut V, argc: usize, kind: i32) -> Run<V> {
    if !is_obj(this) {
        return Err(vm.type_error("an iterator method of a value that is not an object"));
    }
    let f = arg(args, argc, 0);
    if kind != 1 && !callable(f) {
        let e = vm.type_error("an iterator method's callback that is not a function");
        return Err(vm.close_with(this, e));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let out = (|| -> Run<V> {
        let (it, next) = vm.direct(vm.scratch[at], "an iterator method")?;
        // it, next, f, the accumulator (or the list), the counter.
        vm.scratch.extend_from_slice(&[it, next, f, UNDEF, int(0)]);
        if kind == 1 {
            vm.make_room(16)?;
            vm.scratch[at + 4] = vm.new_array(0);
        }
        let mut have = false;
        if kind == 0 && argc >= 2 {
            vm.scratch[at + 4] = *args.add(1);
            have = true;
        }
        loop {
            vm.visit(1)?;
            let (it, next) = (vm.scratch[at + 1], vm.scratch[at + 2]);
            let Some(value) = vm.step(it, next)? else {
                return match kind {
                    0 if !have => {
                        Err(vm.type_error("reduce of an empty iterator with no initial value"))
                    }
                    0 | 1 => Ok(vm.scratch[at + 4]),
                    3 => Ok(FALSE),
                    4 => Ok(TRUE),
                    _ => Ok(UNDEF),
                };
            };
            let index = vm.scratch[at + 5];
            vm.scratch[at + 5] = num(to_f64(index) + 1.0);
            if kind == 1 {
                vm.scratch.push(value);
                let grows = 2 * vm.array_len(vm.scratch[at + 4]) + 8;
                let room = vm.make_room(16 + grows);
                let value = vm.scratch.pop().unwrap();
                room?;
                vm.array_push(vm.scratch[at + 4], value);
                continue;
            }
            if kind == 0 && !have {
                vm.scratch[at + 4] = value;
                have = true;
                continue;
            }
            vm.scratch.push(value);
            let r = if kind == 0 {
                vm.call(
                    vm.scratch[at + 3],
                    UNDEF,
                    &[vm.scratch[at + 4], value, index],
                )
            } else {
                vm.call(vm.scratch[at + 3], UNDEF, &[value, index])
            };
            let value = vm.scratch.pop().unwrap();
            let r = match r {
                Ok(r) => r,
                Err(e) => return Err(vm.close_with(vm.scratch[at + 1], e)),
            };
            match kind {
                0 => vm.scratch[at + 4] = r,
                3 if vm.truthy(r) => {
                    vm.close(vm.scratch[at + 1])?;
                    return Ok(TRUE);
                }
                4 if !vm.truthy(r) => {
                    vm.close(vm.scratch[at + 1])?;
                    return Ok(FALSE);
                }
                5 if vm.truthy(r) => {
                    vm.scratch.push(value);
                    let closed = vm.close(vm.scratch[at + 1]);
                    let value = vm.scratch.pop().unwrap();
                    closed?;
                    return Ok(value);
                }
                _ => {}
            }
        }
    })();
    vm.scratch.truncate(at);
    out
}
pub unsafe fn reduce(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 0)
}
pub unsafe fn to_array(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 1)
}
pub unsafe fn for_each(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 2)
}
pub unsafe fn some(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 3)
}
pub unsafe fn every(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 4)
}
pub unsafe fn find(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    eager(vm, this, args, argc, 5)
}

/// `Iterator.from(O)`: an iterator that inherits from %Iterator.prototype%
/// as it is; any other is wrapped so that it does.
pub unsafe fn from(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (it, next) = flattenable(vm, arg(args, argc, 0), true)?;
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[it, next]);
    let out = (|| -> Run<V> {
        let proto = vm.collection_proto(b"Iterator");
        let mut o = vm.proto_of(vm.scratch[at]);
        while is_obj(o) {
            vm.visit(1)?;
            if o == proto {
                return Ok(vm.scratch[at]);
            }
            o = vm.proto_of(o);
        }
        // %WrapForValidIteratorPrototype%: a helper that answers the values.
        lazy_over(vm, vm.scratch[at], vm.scratch[at + 1], UNDEF)
    })();
    vm.scratch.truncate(at);
    out
}
/// A wrapping helper over `(it, next)` with `f`, for `Iterator.from`.
unsafe fn lazy_over(vm: &mut Vm, it: V, next: V, f: V) -> Run<V> {
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[it, next, f]);
    let out = (|| -> Run<V> {
        let proto = vm.helper_proto(true)?;
        vm.scratch.push(proto);
        vm.make_room(64)?;
        let proto = vm.scratch.pop().unwrap();
        let shape = vm.root_shape(proto, K_OBJ, 8);
        let o = vm.new_object(shape);
        let values = [
            vm.scratch[at],
            vm.scratch[at + 1],
            int(MAP),
            vm.scratch[at + 2],
            num(0.0),
            UNDEF,
            UNDEF,
            int(0),
        ];
        for (k, v) in values.into_iter().enumerate() {
            let a = vm.atom(FIELDS[k]);
            vm.add(o, a, A_HIDDEN, v);
        }
        Ok(o)
    })();
    vm.scratch.truncate(at);
    out
}
