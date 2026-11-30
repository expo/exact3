use super::*;
use core_builtin::arg;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
pub(super) const ASYNC_FROM_SYNC: i32 = 14;
pub(super) const CAPABILITY_EXECUTOR: usize = 15;
pub(super) const ANY_REJECT_ELEMENT: usize = 16;
pub(super) const KEYED_ELEMENT: usize = 18;

pub(super) fn valid_record(w: &[V], version: u32) -> bool {
    let kind = |i: usize, k| {
        w.get(i)
            .and_then(|v| v.reference())
            .is_some_and(|(t, _)| t == k)
    };
    match w.first().copied().and_then(Realm::index) {
        Some(0 | 1) => w.len() == 3 && kind(1, K::Promise) && kind(2, K::Cell),
        Some(8) => w.len() == 4 && kind(1, K::Promise),
        Some(9) => w.len() == 3 && kind(1, K::Promise) && kind(2, K::Suspended),
        Some(10 | 11) => w.len() == 3 && kind(1, K::AsyncGenerator) && kind(2, K::Suspended),
        Some(12 | 13) => {
            w.len() == 3
                && kind(1, K::AsyncGenerator)
                && (w[2] == V::UNDEFINED || kind(2, K::Suspended))
        }
        Some(14) => {
            version >= 11
                && w.len() == 3
                && w[1].as_bool().is_some()
                && (w[2] == V::UNDEFINED || kind(2, K::IteratorRecord))
        }
        Some(2) => w.len() == 3,
        Some(3) => w.len() == 2,
        Some(4 | 5 | 6) => {
            w.len() == 5
                && kind(1, K::Promise)
                && kind(2, K::Array)
                && kind(3, K::Cell)
                && Realm::index(w[4]).is_some()
        }
        Some(7) => w.len() == 3 && w[2].as_bool().is_some(),
        Some(CAPABILITY_EXECUTOR) => version >= 12 && w.len() == 2 && kind(1, K::Array),
        Some(ANY_REJECT_ELEMENT) => {
            version >= 12
                && w.len() == 6
                && kind(1, K::Array)
                && kind(2, K::Slots)
                && kind(3, K::Cell)
                && w[5].as_bool().is_some()
        }
        Some(KEYED_ELEMENT) => {
            version >= 19
                && w.len() == 7
                && kind(1, K::Array)
                && kind(2, K::Cell)
                && kind(4, K::Cell)
                && Realm::index(w[5]).is_some()
                && matches!(Realm::index(w[6]), Some(0..=2))
        }
        _ => false,
    }
}
impl Realm {
    /// A promise that fulfills when every promise in `list` has fulfilled
    /// and rejects with the first rejection, through internal reactions that
    /// call no script: a module waiting on its asynchronous dependencies.
    pub(super) fn await_all(&mut self, list: V) -> Run<V> {
        let items = self.materialize(list)?;
        let result = self.promise()?;
        self.root(result)?;
        let pending: Vec<_> = items
            .into_iter()
            .filter(|&v| self.kind_matches(v, K::Promise))
            .collect();
        let values = self.record(K::Array, &vec![V::UNDEFINED; pending.len()], None)?;
        self.root(values)?;
        let count = self.record(K::Cell, &[V::number(pending.len() as f64)], None)?;
        self.root(count)?;
        for (i, promise) in pending.iter().enumerate() {
            let element = [V::int(4), result, values, count, V::number(i as f64)];
            let reaction = self.record(K::NativeFn, &element, None)?;
            self.root(reaction)?;
            self.react(*promise, reaction, V::UNDEFINED)?;
        }
        if pending.is_empty() {
            self.settle(result, values, false)?;
        }
        Ok(result)
    }
    /// A module body's completion as its evaluator publishes it: a promise
    /// that has already fulfilled is a synchronous completion, one that has
    /// already rejected throws its reason synchronously, and a pending one
    /// stays a promise (ECMA-262 §16.2.1.5.3.1: a module is asynchronous only
    /// while it waits).
    pub(super) fn settled_module(&mut self, value: V) -> Run<V> {
        if !self.kind_matches(value, K::Promise) {
            return Ok(value);
        }
        match self.status(value)? {
            (1, _) => Ok(V::UNDEFINED),
            (2, reason) => {
                let text = self.describe_thrown(reason)?;
                self.thrown = Some(reason);
                Err(Failure::Thrown(text.into()))
            }
            _ => Ok(value),
        }
    }
    pub(super) fn call_resolver(&mut self, cb: V, args: &[V], host: &mut dyn Host) -> Run<V> {
        let arg = arg(args, 0);
        let tag = self.word(cb, K::NativeFn, 0)?;
        if tag == V::int(CAPABILITY_EXECUTOR as i32) {
            return self.capture_promise_capability(cb, args);
        }
        if tag == V::int(ANY_REJECT_ELEMENT as i32) {
            return self.reject_any_element(cb, arg, host);
        }
        if tag == V::int(KEYED_ELEMENT as i32) {
            return self.finish_keyed_element(cb, arg, host);
        }
        if tag == V::int(crate::snapshot::PROXY_REVOKE) {
            return self.revoke_proxy(self.word(cb, K::NativeFn, 1)?);
        }
        if tag != V::int(0) && tag != V::int(1) {
            return Err(type_error());
        }
        let used = self.word(cb, K::NativeFn, 2)?;
        if self.word(used, K::Cell, 0)? != V::bool(true) {
            self.state.heap.set_word(used, 0, V::bool(true))?;
            let p = self.word(cb, K::NativeFn, 1)?;
            self.settle_js(p, arg, tag == V::int(1), host)?;
        }
        Ok(V::UNDEFINED)
    }
    pub(super) fn settle_js(&mut self, p: V, v: V, reject: bool, host: &mut dyn Host) -> Run<()> {
        if self.status(p)?.0 != 0 {
            return Ok(());
        }
        if !reject && v == p {
            let err = self.thrown_value("TypeError: promise cycle")?;
            self.root(err)?;
            return self.settle(p, err, true);
        }
        if !reject && v.is_object() && !self.kind_matches(v, K::Promise) {
            return self.thenable_job(p, v, host);
        }
        self.settle(p, v, reject)
    }
    /// Resolves `p` with the object `v`: a callable `then` runs in a job
    /// (NewPromiseResolveThenableJob), otherwise `v` is the value.
    fn thenable_job(&mut self, p: V, v: V, host: &mut dyn Host) -> Run<()> {
        match self.get_value(v, seam::Key::Name(b"then"), host) {
            Ok(f) if self.is_callable(f) => {
                self.root(f)?;
                let adopted = self.promise()?;
                self.root(adopted)?;
                self.settle(p, adopted, false)?;
                let job = self.record(K::NativeFn, &[V::int(8), adopted, f, v], None)?;
                self.root(job)?;
                self.reserve(32)?;
                self.jobs.push_back(Job {
                    callback: job,
                    arg: V::UNDEFINED,
                    target: V::UNDEFINED,
                    reject: false,
                });
                self.aux_charge += 32;
                Ok(())
            }
            Err(Failure::Thrown(s)) => {
                let err = self.thrown_value(&s)?;
                self.root(err)?;
                self.settle(p, err, true)
            }
            Err(e) => Err(e),
            _ => self.settle(p, v, false),
        }
    }
    fn invoke_executor(&mut self, p: V, f: V, receiver: V, host: &mut dyn Host) -> Run<()> {
        let used = self.record(K::Cell, &[V::bool(false)], None)?;
        self.root(used)?;
        let resolve = self.record(K::NativeFn, &[V::int(0), p, used], None)?;
        self.root(resolve)?;
        let reject = self.record(K::NativeFn, &[V::int(1), p, used], None)?;
        self.root(reject)?;
        self.native_promise_callback_fields(resolve, 1)?;
        self.native_promise_callback_fields(reject, 1)?;
        if let Err(e) = self.callback(f, receiver, &[resolve, reject], host) {
            if let Failure::Thrown(s) = e {
                let err = self.thrown_value(&s)?;
                self.root(err)?;
                self.call_resolver(reject, &[err], host)?;
            } else {
                return Err(e);
            }
        }
        Ok(())
    }
    pub(super) fn promise_construct(&mut self, executor: V, host: &mut dyn Host) -> Run<V> {
        if !self.is_callable(executor) {
            return Err(type_error());
        }
        let p = self.promise()?;
        self.root(p)?;
        self.invoke_executor(p, executor, V::UNDEFINED, host)?;
        Ok(p)
    }
    /// PromiseResolve(%Promise%, v) (ECMA-262 §27.2.4.7.1): a promise whose
    /// constructor is %Promise% is itself; anything else is resolved into a
    /// new promise, a thenable through its own `then`.
    pub(super) fn resolved(&mut self, v: V, reject: bool, host: &mut dyn Host) -> Run<V> {
        self.root(v)?;
        if !reject && self.kind_matches(v, K::Promise) {
            let constructor = self.get_value(v, seam::Key::Name(b"constructor"), host)?;
            if constructor == self.core_global(b"Promise")? {
                return Ok(v);
            }
            // Another constructor's promise is a thenable: its own `then` runs
            // in a job (§27.2.2.2).
            let p = self.promise()?;
            self.root(p)?;
            self.thenable_job(p, v, host)?;
            return Ok(p);
        }
        let p = self.promise()?;
        self.root(p)?;
        self.settle_js(p, v, reject, host)?;
        Ok(p)
    }
    pub(super) fn await_resolved(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        self.resolved(value, false, host)
    }
    pub(super) fn named(&mut self, obj: V, name: &[u8], v: V) -> Run<()> {
        self.root(v)?;
        let key = self.name_string(name)?;
        self.root(key)?;
        self.store_property(obj, key, v)
    }
    pub(super) fn promise_settlement(&mut self, value: V, rejected: bool) -> Run<V> {
        self.root(value)?;
        let object = self.empty_object()?;
        self.root(object)?;
        let status = self.text(if rejected { b"rejected" } else { b"fulfilled" })?;
        self.named(object, b"status", status)?;
        self.named(object, if rejected { b"reason" } else { b"value" }, value)?;
        Ok(object)
    }
    pub(super) fn promise_builtin(
        &mut self,
        group: Group,
        name: Op,
        p: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let x = arg(args, 0);
        if group == Group::StaticPromise {
            match name {
                Op::ArraySpecies => return Ok(p),
                Op::PromiseTry => return self.promise_try(p, args, host),
                Op::WithResolvers => return self.promise_with_resolvers(p, host),
                Op::AllKeyed | Op::AllSettledKeyed => {
                    return self.promise_all_keyed(p, x, name == Op::AllSettledKeyed, host);
                }
                _ => {}
            }
            if name == Op::Any {
                return self.promise_any(p, x, host);
            }
            if matches!(name, Op::Resolve | Op::Reject) {
                return self.promise_static_result(p, x, name == Op::Reject, host);
            }
            let result = self.promise()?;
            self.root(result)?;
            let combined = (|| {
                let mut iter = self.iterator(x, false, host)?;
                let vals = self.record(K::Array, &[], None)?;
                self.root(vals)?;
                let count = self.record(K::Cell, &[V::int(0)], None)?;
                self.root(count)?;
                let mode = match name {
                    Op::All => 4,
                    Op::Race => 5,
                    _ => 6,
                };
                let mut n = 0usize;
                loop {
                    let base = self.roots.len();
                    let Some(v) = self.next_value(&mut iter, host)? else {
                        break;
                    };
                    self.root(v)?;
                    let p = self.resolved(v, false, host)?;
                    self.root(p)?;
                    let cb = self.record(
                        K::NativeFn,
                        &[V::int(mode), result, vals, count, V::number(n as f64)],
                        None,
                    )?;
                    self.root(cb)?;
                    let child = self.promise()?;
                    self.root(child)?;
                    self.react(p, cb, child)?;
                    self.roots.truncate(base);
                    n += 1;
                }
                self.state.heap.set_word(count, 0, V::number(n as f64))?;
                if n == 0 && mode != 5 {
                    self.settle(result, vals, false)?
                }
                Ok(())
            })();
            if let Err(e) = combined {
                if let Failure::Thrown(s) = e {
                    let err = self.thrown_value(&s)?;
                    self.root(err)?;
                    self.settle(result, err, true)?;
                } else {
                    return Err(e);
                }
            }
            return Ok(result);
        }
        self.kind(p, K::Promise)?;
        let child = self.promise()?;
        self.root(child)?;
        let cb = match name {
            Op::Finally => self.record(K::NativeFn, &[V::int(3), x], None)?,
            _ => {
                let (ok, err) = if name == Op::Catch {
                    (V::UNDEFINED, x)
                } else {
                    (x, arg(args, 1))
                };
                self.record(K::NativeFn, &[V::int(2), ok, err], None)?
            }
        };
        self.root(cb)?;
        self.react(p, cb, child)?;
        Ok(child)
    }
    pub(super) fn reaction(
        &mut self,
        cb: V,
        v: V,
        err: bool,
        host: &mut dyn Host,
    ) -> Run<(V, bool)> {
        let tag = Self::index(self.word(cb, K::NativeFn, 0)?).ok_or_else(type_error)?;
        match tag {
            9 => {
                let promise = self.word(cb, K::NativeFn, 1)?;
                let frame = self.word(cb, K::NativeFn, 2)?;
                self.advance_async(
                    promise,
                    frame,
                    if err {
                        suspension::Resume::Throw
                    } else {
                        suspension::Resume::Next
                    },
                    v,
                    host,
                )?;
                Ok((V::UNDEFINED, false))
            }
            10..=13 => self
                .async_generator_job(tag, cb, v, err, host)
                .map(|()| (V::UNDEFINED, false)),
            14 => {
                let iterator = self.word(cb, K::NativeFn, 2)?;
                if err {
                    self.close_after_rejection(iterator, host)?;
                    return Ok((v, true));
                }
                let done = self.word(cb, K::NativeFn, 1)? == V::bool(true);
                Ok((self.iterator_result(v, done)?, false))
            }
            8 => {
                let p = self.word(cb, K::NativeFn, 1)?;
                let f = self.word(cb, K::NativeFn, 2)?;
                let receiver = self.word(cb, K::NativeFn, 3)?;
                self.invoke_executor(p, f, receiver, host)?;
                Ok((V::UNDEFINED, false))
            }
            2 | 3 => {
                let f = self.word(cb, K::NativeFn, if tag == 2 && err { 2 } else { 1 })?;
                if !self.is_callable(f) {
                    return Ok((v, err));
                }
                if tag == 2 {
                    return Ok((self.callback(f, V::UNDEFINED, &[v], host)?, false));
                }
                let after = self.callback(f, V::UNDEFINED, &[], host)?;
                self.root(after)?;
                let after = self.resolved(after, false, host)?;
                self.root(after)?;
                let pass = self.record(K::NativeFn, &[V::int(7), v, V::bool(err)], None)?;
                self.root(pass)?;
                let child = self.promise()?;
                self.root(child)?;
                self.react(after, pass, child)?;
                Ok((child, false))
            }
            7 => {
                if err {
                    Ok((v, true))
                } else {
                    Ok((
                        self.word(cb, K::NativeFn, 1)?,
                        self.word(cb, K::NativeFn, 2)? == V::bool(true),
                    ))
                }
            }
            4..=6 => {
                let result = self.word(cb, K::NativeFn, 1)?;
                if tag == 5 || tag == 4 && err {
                    self.settle(result, v, err)?
                } else {
                    let vals = self.word(cb, K::NativeFn, 2)?;
                    let count = self.word(cb, K::NativeFn, 3)?;
                    let i = Self::index(self.word(cb, K::NativeFn, 4)?).ok_or_else(type_error)?;
                    let value = if tag == 6 {
                        self.promise_settlement(v, err)?
                    } else {
                        v
                    };
                    self.array_set(vals, i, value)?;
                    let n = Self::index(self.word(count, K::Cell, 0)?)
                        .and_then(|n| n.checked_sub(1))
                        .ok_or_else(type_error)?;
                    self.state.heap.set_word(count, 0, V::number(n as f64))?;
                    if n == 0 {
                        self.settle(result, vals, false)?
                    }
                }
                Ok((V::UNDEFINED, false))
            }
            _ => Err(type_error()),
        }
    }
}
