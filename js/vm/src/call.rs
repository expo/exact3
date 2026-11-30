use super::*;
use core_builtin::arg;
use exact_js_builtins_core::{Group, Operation as Op};
use heap::type_error;
use vm::Control;

pub(super) const DISCARD: u32 = u32::MAX;
pub(super) const NATIVE_LIMIT: u32 = 32;

impl Realm {
    #[inline]
    pub(super) fn store_call(&mut self, dest: u32, result: Option<V>) -> Run<Control> {
        if let Some(value) = result {
            if dest != DISCARD {
                let base = self.frames.last().unwrap().base();
                self.regs[base + dest as usize] = value;
            }
        }
        Ok(Control::Next)
    }

    /// Counts a call by the kind of callee it reaches; development only.
    #[inline(always)]
    pub(super) fn count_call(&self, _kind: usize) {
        #[cfg(debug_assertions)]
        counts::bump(&self.state.counts.calls[_kind], 1);
    }

    pub(super) fn dispatch_call(
        &mut self,
        mut target: V,
        mut receiver: V,
        mut args: Vec<V>,
        mut construct: bool,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        loop {
            if self.kind_matches(target, K::BoundFn) {
                self.count_call(counts::BOUND);
                self.spend(1)?;
                args = self.bound_arguments(target, &args)?;
                if !construct {
                    receiver = self.word(target, K::BoundFn, 1)?;
                }
                target = self.bound_target(target)?;
                if construct && self.kind_matches(target, K::Class) {
                    target = self.constructor(target)?;
                    if target == V::UNDEFINED {
                        return Ok(Some(receiver));
                    }
                    construct = false;
                }
                continue;
            }
            let identity = self.builtin_identity(target)?.unwrap_or(target);
            if let Some(method) = identity.core_operation() {
                self.count_call(counts::NATIVE);
                #[cfg(debug_assertions)]
                self.executed
                    .insert(((method.0 as u32) << 16) | method.1 as u32);
                match method {
                    (Group::Function, Op::Call | Op::Apply) => {
                        if construct || !self.is_callable(receiver) {
                            return Err(type_error());
                        }
                        self.spend(args.len() as u64)?;
                        target = receiver;
                        receiver = arg(&args, 0);
                        if method.1 == Op::Apply {
                            args = self.apply_arguments(arg(&args, 1), host)?;
                        } else if !args.is_empty() {
                            args.remove(0);
                        }
                        continue;
                    }
                    (Group::Global, Op::CallArray) if !construct => {
                        self.spend(args.len() as u64)?;
                        target = arg(&args, 0);
                        receiver = arg(&args, 1);
                        args = self.materialize(arg(&args, 2))?;
                        continue;
                    }
                    _ => {
                        return self
                            .dispatch_builtin(method, receiver, &args, construct, dest, host);
                    }
                }
            }
            if self.kind_matches(target, K::Closure) {
                self.count_call(counts::ORDINARY);
                args.insert(0, receiver);
                self.frame(self.function(target)?, target, &args, dest)?;
                return Ok(None);
            }
            if target.handle_id(K::Proxy).is_some() && !construct && self.is_callable(target) {
                // [[Call]] of a proxy (ECMA-262 §10.5.12) continues as a VM call
                // of its target, or of its `apply` trap with (target, this, list).
                let (inner, handler, trap) = self.trap_method(target, proxy::Trap::Apply, host)?;
                if matches!(trap, V::NULL | V::UNDEFINED) {
                    target = inner;
                    continue;
                }
                self.count_call(counts::TRAP);
                self.spend(args.len() as u64)?;
                self.root_all(&[inner, handler, trap, receiver])?;
                self.root_all(&args)?;
                let list = self.record(K::Array, &args, None)?;
                self.root(list)?;
                args = vec![inner, receiver, list];
                receiver = handler;
                target = trap;
                continue;
            }
            if !self.kind_matches(target, K::Proxy) {
                self.count_call(counts::NATIVE);
            }
            if target.handle_id(K::Proxy).is_some() && construct {
                // A construct reaching a proxy is its [[Construct]], with the
                // proxy as the new target.
                return self.proxy_construct(target, target, &args, host).map(Some);
            }
            if target.handle_id(K::Proxy).is_some() {
                return self.proxy_call(target, receiver, &args, host).map(Some);
            }
            if self.kind_matches(target, K::NativeFn) {
                return self.call_resolver(target, &args, host).map(Some);
            }
            if self.kind_matches(target, K::Class) {
                let ctor = self.word(target, K::Class, 0)?;
                let method = ctor
                    .core_operation()
                    .filter(|(group, _)| *group == Group::Errors)
                    .ok_or_else(type_error)?;
                let object = self.instance(self.word(target, K::Class, 2)?)?;
                self.root(object)?;
                return self.core_call(method, object, &args, host).map(Some);
            }
            if let Some(id) = identity.typed_id() {
                let typed = self.typed()?;
                if typed.is_constructor(id) == construct {
                    return typed.call(self, id, receiver, &args, host).map(Some);
                }
            }
            if let Some(id) = identity.intl_id() {
                return self
                    .call_intl(id, receiver, &args, construct, host)
                    .map(Some);
            }
            return Err(type_error());
        }
    }

    pub(super) fn dispatch_builtin(
        &mut self,
        method: (Group, Op),
        receiver: V,
        args: &[V],
        construct: bool,
        dest: u32,
        host: &mut dyn Host,
    ) -> Run<Option<V>> {
        if !construct {
            match method {
                (Group::Global, Op::DelegateNext) => {
                    self.spend(args.len() as u64)?;
                    return self.delegate_next(
                        arg(args, 0),
                        arg(args, 1),
                        arg(args, 2),
                        Some(dest),
                        host,
                    );
                }
                (Group::AsyncGenerator, _) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_async_generator(
                        method.1,
                        receiver,
                        arg(args, 0),
                        dest,
                        host,
                    );
                }
                (Group::Generator, _) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_generator(method.1, receiver, arg(args, 0), dest);
                }
                (Group::Global, Op::PrivateGet | Op::PrivateSet | Op::PrivateHas) => {
                    self.spend(args.len() as u64)?;
                    return self.private_access(
                        method.1,
                        arg(args, 0),
                        arg(args, 1),
                        arg(args, 2),
                        dest,
                        host,
                    );
                }
                (Group::Global, Op::InitializeInstance) => {
                    self.spend(args.len() as u64)?;
                    return self.dispatch_initializer(arg(args, 0), arg(args, 1), dest);
                }
                (Group::Global, Op::Construct | Op::ConstructArray) => {
                    self.spend(args.len() as u64)?;
                    let target = arg(args, 0);
                    let new_target = arg(args, 1);
                    return if method.1 == Op::ConstructArray {
                        let values = self.materialize(arg(args, 2))?;
                        self.dispatch_constructor(target, new_target, &values, dest, host)
                    } else {
                        self.dispatch_constructor(
                            target,
                            new_target,
                            args.get(2..).unwrap_or_default(),
                            dest,
                            host,
                        )
                    };
                }
                _ => {}
            }
        }
        self.call_core(method, receiver, args, construct, host)
            .map(Some)
    }
}
