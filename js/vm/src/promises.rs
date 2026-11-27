use super::*;
use core_builtin::arg;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
pub(super) const ASYNC_FROM_SYNC: i32 = 14;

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
        _ => false,
    }
}
impl Realm {
    pub(super) fn call_resolver(&mut self, cb: V, arg: V, host: &mut dyn Host) -> Run<V> {
        let tag = self.word(cb, K::NativeFn, 0)?;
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
                    return Ok(());
                }
                Err(Failure::Thrown(s)) => {
                    let err = self.thrown_value(&s)?;
                    self.root(err)?;
                    return self.settle(p, err, true);
                }
                Err(e) => return Err(e),
                _ => {}
            }
        }
        self.settle(p, v, reject)
    }
    fn invoke_executor(&mut self, p: V, f: V, receiver: V, host: &mut dyn Host) -> Run<()> {
        let used = self.record(K::Cell, &[V::bool(false)], None)?;
        self.root(used)?;
        let resolve = self.record(K::NativeFn, &[V::int(0), p, used], None)?;
        self.root(resolve)?;
        let reject = self.record(K::NativeFn, &[V::int(1), p, used], None)?;
        self.root(reject)?;
        if let Err(e) = self.callback(f, receiver, &[resolve, reject], host) {
            if let Failure::Thrown(s) = e {
                let err = self.thrown_value(&s)?;
                self.root(err)?;
                self.call_resolver(reject, err, host)?;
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
    pub(super) fn resolved(&mut self, v: V, reject: bool, host: &mut dyn Host) -> Run<V> {
        if !reject && self.kind_matches(v, K::Promise) {
            return Ok(v);
        }
        let p = self.promise()?;
        self.root(p)?;
        self.settle_js(p, v, reject, host)?;
        Ok(p)
    }
    pub(super) fn await_resolved(&mut self, value: V, host: &mut dyn Host) -> Run<V> {
        if !self.kind_matches(value, K::Promise) {
            return self.resolved(value, false, host);
        }
        let constructor = self.get_value(value, seam::Key::Name(b"constructor"), host)?;
        if constructor == self.core_global(b"Promise")? {
            return Ok(value);
        }
        let promise = self.promise()?;
        self.root(promise)?;
        self.settle(promise, value, false)?;
        Ok(promise)
    }
    pub(super) fn named(&mut self, obj: V, name: &[u8], v: V) -> Run<()> {
        self.root(v)?;
        let key = self.text(name)?;
        self.root(key)?;
        self.store_property(obj, key, v)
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
            if matches!(name, Op::Resolve | Op::Reject) {
                return self.resolved(x, name == Op::Reject, host);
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
                        let obj = self.empty_object()?;
                        self.root(obj)?;
                        let status = self.text(if err { b"rejected" } else { b"fulfilled" })?;
                        self.named(obj, b"status", status)?;
                        self.named(obj, if err { b"reason" } else { b"value" }, v)?;
                        obj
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
