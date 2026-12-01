//! Proxies: a plain record with no prototype, a header flag, and its target
//! and handler in hidden fields. The flag is tested only where a read, a
//! store or `in` has already missed its cache, so a cached site never
//! meets a proxy: a proxy's shape is its own and no site caches it.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

/// The flag of a proxy record.
pub const F_EXOTIC: u64 = F_CLASS;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

impl Vm {
    #[inline]
    pub unsafe fn is_proxy(&self, v: V) -> bool {
        is_kind(v, K_OBJ) && *ptr(v) & (F_EXOTIC << 40) != 0
    }
    unsafe fn proxy_parts(&mut self, p: V) -> Run<(V, V)> {
        let (t, h) = (self.atom(b"\0proxyTarget"), self.atom(b"\0proxyHandler"));
        let target = *self.own(p, t).unwrap().0;
        let handler = *self.own(p, h).unwrap().0;
        if handler == NULL {
            return Err(self.type_error("an operation on a revoked proxy"));
        }
        Ok((target, handler))
    }
    /// The handler's trap of this name, or none.
    unsafe fn trap(&mut self, p: V, name: &[u8]) -> Run<(V, V, V)> {
        let (target, handler) = self.proxy_parts(p)?;
        let at = self.scratch.len();
        self.scratch.extend_from_slice(&[target, handler]);
        let atom = self.atom(name);
        let trap = self.get(handler, atom);
        let (target, handler) = (self.scratch[at], self.scratch[at + 1]);
        self.scratch.truncate(at);
        Ok((target, handler, trap?))
    }
    pub unsafe fn proxy_get(&mut self, p: V, atom: u32) -> Run<V> {
        let (target, handler, trap) = self.trap(p, b"get")?;
        if trap == UNDEF {
            return self.get(target, atom);
        }
        let key = self.atom_values[atom as usize];
        self.call(trap, handler, &[target, key, p])
    }
    pub unsafe fn proxy_set(&mut self, p: V, atom: u32, v: V) -> Run<()> {
        self.scratch.push(v);
        let parts = self.trap(p, b"set");
        let v = self.scratch.pop().unwrap();
        let (target, handler, trap) = parts?;
        if trap == UNDEF {
            return self.set_site(std::ptr::null_mut(), target, atom, v);
        }
        let key = self.atom_values[atom as usize];
        let ok = self.call(trap, handler, &[target, key, v, p])?;
        if !self.truthy(ok) {
            return Err(self.type_error("a proxy's set trap refused the store"));
        }
        Ok(())
    }
    pub unsafe fn proxy_has(&mut self, p: V, key: V) -> Run<bool> {
        self.scratch.push(key);
        let parts = self.trap(p, b"has");
        let key = self.scratch.pop().unwrap();
        let (target, handler, trap) = parts?;
        if trap == UNDEF {
            return self.has(target, key);
        }
        let r = self.call(trap, handler, &[target, key])?;
        Ok(self.truthy(r))
    }
}

/// `new Proxy(target, handler)`.
pub unsafe fn construct_proxy(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    if !is_obj(arg(args, argc, 0)) || !is_obj(arg(args, argc, 1)) {
        return Err(vm.type_error("a proxy's target and handler must be objects"));
    }
    if matches!(kind_of(ptr(arg(args, argc, 0))), K_FUN | K_NATIVE | K_BOUND) {
        return Err(vm.leaves_out("a proxy of a function is left out"));
    }
    vm.make_room(32)?;
    let shape = vm.root_shape(NULL, K_OBJ, 2);
    let o = vm.new_object(shape);
    let (t, h) = (vm.atom(b"\0proxyTarget"), vm.atom(b"\0proxyHandler"));
    vm.add(o, t, A_HIDDEN, arg(args, argc, 0));
    vm.add(o, h, A_HIDDEN, arg(args, argc, 1));
    *ptr(o) |= F_EXOTIC << 40;
    Ok(o)
}
