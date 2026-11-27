use super::*;
use core_builtin::arg;
use heap::type_error;
use promises::{ANY_REJECT_ELEMENT, CAPABILITY_EXECUTOR};
use seam::Key;

pub(super) struct Capability {
    pub(super) promise: V,
    pub(super) resolve: V,
    pub(super) reject: V,
}

impl Realm {
    pub(super) fn promise_capability(&mut self, ctor: V, host: &mut dyn Host) -> Run<Capability> {
        self.require_constructor(ctor)?;
        let callbacks = self.record(K::Array, &[V::UNDEFINED; 2], None)?;
        self.root(callbacks)?;
        let executor = self.record(
            K::NativeFn,
            &[V::int(CAPABILITY_EXECUTOR as i32), callbacks],
            None,
        )?;
        self.root(executor)?;
        self.native_promise_callback_fields(executor, 2)?;
        let promise = self.construct(ctor, ctor, &[executor], host)?;
        self.root(promise)?;
        let resolve = self.word(callbacks, K::Array, 0)?;
        let reject = self.word(callbacks, K::Array, 1)?;
        if !self.is_callable(resolve) || !self.is_callable(reject) {
            return Err(type_error());
        }
        Ok(Capability {
            promise,
            resolve,
            reject,
        })
    }

    pub(super) fn native_promise_callback_fields(&mut self, function: V, length: i32) -> Run<()> {
        let name = self.text(b"")?;
        self.function_metadata(function, name, V::int(length))
    }

    pub(super) fn promise_static_result(
        &mut self,
        ctor: V,
        value: V,
        reject: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        if !ctor.is_object() {
            return Err(type_error());
        }
        if !reject && self.kind_matches(value, K::Promise) {
            if self.get_value(value, Key::Name(b"constructor"), host)? == ctor {
                return Ok(value);
            }
        }
        if self.builtin_identity(ctor)?.and_then(V::core_operation)
            == Some((
                exact_js_builtins_core::Group::Global,
                exact_js_builtins_core::Operation::NewPromise,
            ))
        {
            let promise = self.promise()?;
            self.root(promise)?;
            self.settle_js(promise, value, reject, host)?;
            return Ok(promise);
        }
        let cap = self.promise_capability(ctor, host)?;
        self.callback(
            if reject { cap.reject } else { cap.resolve },
            V::UNDEFINED,
            &[value],
            host,
        )?;
        Ok(cap.promise)
    }

    pub(super) fn capture_promise_capability(&mut self, executor: V, args: &[V]) -> Run<V> {
        let callbacks = self.word(executor, K::NativeFn, 1)?;
        if self.word(callbacks, K::Array, 0)? != V::UNDEFINED
            || self.word(callbacks, K::Array, 1)? != V::UNDEFINED
        {
            return Err(type_error());
        }
        self.record(K::Array, &[arg(args, 0), arg(args, 1)], Some(callbacks))?;
        Ok(V::UNDEFINED)
    }

    pub(super) fn promise_any(&mut self, ctor: V, iterable: V, host: &mut dyn Host) -> Run<V> {
        let capability = self.promise_capability(ctor, host)?;
        let mut iterator = V::UNDEFINED;
        let result = (|| {
            let resolve = self.get_value(ctor, Key::Name(b"resolve"), host)?;
            if !self.is_callable(resolve) {
                return Err(type_error());
            }
            self.root(resolve)?;
            iterator = self.iterator_record(iterable, host)?;
            self.root(iterator)?;
            let errors = self.record(K::Array, &[V::UNDEFINED], None)?;
            self.root(errors)?;
            let remaining = self.record(K::Cell, &[V::int(1)], None)?;
            self.root(remaining)?;
            let scope = self.roots.len();
            while let Some(value) = self.iterator_take(iterator, true, host)? {
                self.root(value)?;
                let previous = self.word(errors, K::Array, 0)?;
                let entry = self.record(K::Slots, &[previous, V::UNDEFINED], None)?;
                self.root(entry)?;
                self.state.heap.set_word(errors, 0, entry)?;

                let next = self.callback(resolve, ctor, &[value], host)?;
                self.root(next)?;
                let rejected = self.record(
                    K::NativeFn,
                    &[
                        V::int(ANY_REJECT_ELEMENT as i32),
                        errors,
                        entry,
                        remaining,
                        capability.reject,
                        V::bool(false),
                    ],
                    None,
                )?;
                self.root(rejected)?;
                self.native_promise_callback_fields(rejected, 1)?;
                let count = self.any_remaining(remaining)?;
                self.state
                    .heap
                    .set_word(remaining, 0, V::number((count + 1) as f64))?;
                let then = self.get_value(next, Key::Name(b"then"), host)?;
                self.callback(then, next, &[capability.resolve, rejected], host)?;
                self.roots.truncate(scope);
            }
            self.finish_any_element(errors, remaining, capability.reject, host)
        })();
        if let Err(failure) = result {
            let Failure::Thrown(message) = failure else {
                return Err(failure);
            };
            let error = self.thrown_value(&message)?;
            self.root(error)?;
            self.close_after_rejection(iterator, host)?;
            self.callback(capability.reject, V::UNDEFINED, &[error], host)?;
        }
        Ok(capability.promise)
    }

    fn any_remaining(&self, cell: V) -> Run<usize> {
        Self::index(self.word(cell, K::Cell, 0)?).ok_or_else(type_error)
    }

    pub(super) fn reject_any_element(
        &mut self,
        function: V,
        reason: V,
        host: &mut dyn Host,
    ) -> Run<V> {
        if self.word(function, K::NativeFn, 5)? == V::bool(true) {
            return Ok(V::UNDEFINED);
        }
        let errors = self.word(function, K::NativeFn, 1)?;
        let entry = self.word(function, K::NativeFn, 2)?;
        let remaining = self.word(function, K::NativeFn, 3)?;
        let reject = self.word(function, K::NativeFn, 4)?;
        self.state.heap.set_word(function, 5, V::bool(true))?;
        self.state.heap.set_word(entry, 1, reason)?;
        self.finish_any_element(errors, remaining, reject, host)?;
        Ok(V::UNDEFINED)
    }

    fn finish_any_element(
        &mut self,
        errors: V,
        remaining: V,
        reject: V,
        host: &mut dyn Host,
    ) -> Run<()> {
        let count = self
            .any_remaining(remaining)?
            .checked_sub(1)
            .ok_or_else(type_error)?;
        self.state
            .heap
            .set_word(remaining, 0, V::number(count as f64))?;
        if count == 0 {
            let values = self.any_errors_in_order(errors)?;
            self.root(values)?;
            let class = self.error_class(V::builtin("errors", b"AggregateError").unwrap())?;
            let proto = self.word(class, K::Class, 2)?;
            let error = self.instance(proto)?;
            self.root(error)?;
            self.named_hidden(error, b"errors", values)?;
            self.callback(reject, V::UNDEFINED, &[error], host)?;
        }
        Ok(())
    }

    fn any_errors_in_order(&mut self, errors: V) -> Run<V> {
        let scope = self.roots.len();
        let mut entry = self.word(errors, K::Array, 0)?;
        while entry != V::UNDEFINED {
            self.spend(1)?;
            self.root(self.word(entry, K::Slots, 1)?)?;
            entry = self.word(entry, K::Slots, 0)?;
        }
        self.spend((self.roots.len() - scope) as u64)?;
        self.roots[scope..].reverse();
        self.record_roots(K::Array, scope, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    struct Door;
    impl Host for Door {
        fn call_sync(
            &mut self,
            _: u32,
            _: Vec<exact_js_vm_api::HostArg>,
        ) -> Result<exact_js_vm_api::HostValue, String> {
            Err("synchronous operation unavailable".into())
        }
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected request")
        }
    }

    #[test]
    fn seeded_pending_any_restores_and_rejects_in_input_order() {
        let limits = Limits::default();
        let mut realm = Realm::new(limits, Default::default());
        let mut body = Function::new("noop", 1);
        body.emit(Op::Return, &[0]);
        let mut artifact = BytecodeArtifact::new(vec![body]);
        artifact.globals = 3;
        realm
            .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
            .unwrap();
        let first = realm.promise().unwrap();
        realm.state.globals[0] = first;
        let second = realm.promise().unwrap();
        realm.state.globals[1] = second;
        let iterable = realm.record(K::Array, &[first, second], None).unwrap();
        realm.root(iterable).unwrap();
        let ctor = realm.core_global(b"Promise").unwrap();
        realm.state.globals[2] = realm.promise_any(ctor, iterable, &mut Door).unwrap();
        realm.roots.clear();
        let snapshot = realm.snapshot().unwrap();
        let image = Realm::encode_snapshot(&snapshot);
        let mut old = image.clone();
        old.bytes[4..8].copy_from_slice(&11u32.to_le_bytes());
        old.digest = Sha256::digest(&old.bytes).into();
        let refusal = Realm::from_checkpoint(&old, limits).err().unwrap();
        assert!(refusal.message.contains("record layout"), "{refusal:?}");

        let mut aborted = Realm::fork(&snapshot).unwrap();
        aborted.settle(first, V::int(11), true).unwrap();
        aborted.state.limits.task_fuel = 0;
        assert_eq!(
            aborted.step_task(&mut Door).failed,
            Some(Failure::Limit(LimitKind::Fuel))
        );
        assert!(aborted.snapshot().is_err());
        assert_eq!(Realm::encode_snapshot(&snapshot).bytes, image.bytes);

        let mut forked = Realm::fork(&snapshot).unwrap();
        let mut restored = Realm::from_checkpoint(&image, limits).unwrap();
        let mut images = Vec::new();
        for live in [&mut realm, &mut forked, &mut restored] {
            let result = live.state.globals[2];
            live.settle(second, V::int(22), true).unwrap();
            assert_eq!(live.step_task(&mut Door).failed, None);
            assert_eq!(live.status(result).unwrap().0, 0);
            live.settle(first, V::int(11), true).unwrap();
            assert_eq!(live.step_task(&mut Door).failed, None);
            let (status, error) = live.status(result).unwrap();
            assert_eq!(status, 2);
            let errors = live
                .get_value(error, Key::Name(b"errors"), &mut Door)
                .unwrap();
            assert_eq!(live.array_length(errors), Ok(2));
            assert_eq!(live.array_element(errors, 0), Ok(V::int(11)));
            assert_eq!(live.array_element(errors, 1), Ok(V::int(22)));
            images.push(Realm::encode_snapshot(&live.snapshot().unwrap()).bytes);
        }
        assert_eq!(images[0], images[1]);
        assert_eq!(images[1], images[2]);
    }

    #[test]
    fn seeded_promise_any_collects_and_publishes_each_reason_once() {
        for length in [16, 128] {
            // `scale` 0 is the seeded implementation whose debits are removed.
            let measure = |scale| {
                let mut realm = Realm::new(Default::default(), Default::default());
                let list = realm.record(K::Array, &[V::UNDEFINED], None).unwrap();
                realm.root(list).unwrap();
                let mut previous = V::UNDEFINED;
                for index in 0..length {
                    let node = realm
                        .record(K::Slots, &[previous, V::int(index)], None)
                        .unwrap();
                    realm.state.heap.set_word(list, 0, node).unwrap();
                    previous = node;
                }
                let start = Instant::now();
                realm.debit_scale = scale;
                let fuel = realm.state.fuel;
                {
                    let array = realm.any_errors_in_order(list).unwrap();
                    assert_eq!(realm.array_length(array), Ok(length as usize));
                    for index in 0..length {
                        assert_eq!(
                            realm.array_element(array, index as usize),
                            Ok(V::int(index))
                        );
                    }
                }
                let work = realm.state.fuel - fuel;
                println!(
                    "Promise.any length={length} work={work} elapsed={:?}",
                    start.elapsed()
                );
                work
            };
            let within_bound = |work| work == (2 * length) as u64;
            assert!(within_bound(measure(1)));
            assert!(!within_bound(measure(0)));
        }
    }
}
