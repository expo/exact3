//! Property attributes and accessors: `Object.defineProperty` and its
//! kin, class and literal accessors, and errors as records under their
//! class's prototype. Attributes live in shapes, so a cached read or store
//! never meets an accessor or a read-only slot: a site caches only a data
//! property its shape says is writable, and a record that takes no more
//! properties fails the cached add's flag test.
use crate::forms::key_atom;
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

/// What a property descriptor record names; `get`, `set` and `value` are
/// held in scratch registers from `base` on.
struct Desc {
    base: usize,
    value: bool,
    get: bool,
    set: bool,
    writable: Option<bool>,
    enumerable: Option<bool>,
    configurable: Option<bool>,
}

unsafe fn callable(v: V) -> bool {
    is_obj(v) && matches!(kind_of(ptr(v)), K_FUN | K_NATIVE | K_BOUND)
}

impl Vm {
    unsafe fn field(&mut self, desc: V, name: &[u8]) -> Run<Option<V>> {
        let atom = self.atom(name);
        if self.find(desc, atom).is_none() {
            return Ok(None);
        }
        Ok(Some(self.get(desc, atom)?))
    }
    /// Reads a descriptor; its values are rooted in scratch.
    unsafe fn descriptor(&mut self, desc: V) -> Run<Desc> {
        if !is_obj(desc) {
            return Err(self.type_error("a property descriptor that is not an object"));
        }
        let base = self.scratch.len();
        self.scratch.extend_from_slice(&[desc, UNDEF, UNDEF, UNDEF]);
        let mut d = Desc {
            base,
            value: false,
            get: false,
            set: false,
            writable: None,
            enumerable: None,
            configurable: None,
        };
        for (i, name) in [
            &b"enumerable"[..],
            b"configurable",
            b"value",
            b"writable",
            b"get",
            b"set",
        ]
        .into_iter()
        .enumerate()
        {
            let desc = self.scratch[base];
            let Some(v) = self.field(desc, name)? else {
                continue;
            };
            match i {
                0 => d.enumerable = Some(self.truthy(v)),
                1 => d.configurable = Some(self.truthy(v)),
                2 => {
                    d.value = true;
                    self.scratch[base + 1] = v;
                }
                3 => d.writable = Some(self.truthy(v)),
                4 => {
                    if !callable(v) && v != UNDEF {
                        return Err(self.type_error("a getter that is not callable"));
                    }
                    d.get = true;
                    self.scratch[base + 2] = v;
                }
                _ => {
                    if !callable(v) && v != UNDEF {
                        return Err(self.type_error("a setter that is not callable"));
                    }
                    d.set = true;
                    self.scratch[base + 3] = v;
                }
            }
        }
        if (d.get || d.set) && (d.value || d.writable.is_some()) {
            return Err(self.type_error("a descriptor with both a value and an accessor"));
        }
        Ok(d)
    }
    fn same_value(a: V, b: V) -> bool {
        if is_num(a) && is_num(b) {
            let (x, y) = (to_f64(a), to_f64(b));
            return x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan());
        }
        a == b
    }
    /// Whether the floor keeps `o`'s properties in its shape: an array's
    /// elements and a built-in's permanent record are left out.
    unsafe fn shaped(&mut self, o: V, what: &str) -> Run<()> {
        if !is_obj(o) {
            return Err(self.type_error(&format!("{what} of a value that is not an object")));
        }
        match kind_of(ptr(o)) {
            K_OBJ | K_FUN | K_GEN => Ok(()),
            _ => Err(self.leaves_out(&format!("{what} of a record that is not plain is left out"))),
        }
    }
    /// `[[DefineOwnProperty]]` of the record in scratch `at` from `d`.
    unsafe fn define_from(&mut self, at: usize, atom: u32, d: &Desc) -> Run<()> {
        self.make_room(64)?;
        let o = self.scratch[at];
        let accessor = d.get || d.set;
        let existing = self.own(o, atom).map(|(slot, attrs, _)| (*slot, attrs));
        let (attrs, v) = match existing {
            None => {
                if *ptr(o) & (F_NOEXT << 40) != 0 {
                    return Err(self.type_error("defining a property on a record that takes none"));
                }
                let mut attrs = 0;
                if d.enumerable != Some(true) {
                    attrs |= A_HIDDEN;
                }
                if d.configurable != Some(true) {
                    attrs |= A_FIXED;
                }
                if accessor {
                    let pair = self.new_slots(2);
                    *ptr(pair).add(2) = self.scratch[d.base + 2];
                    *ptr(pair).add(3) = self.scratch[d.base + 3];
                    (attrs | A_ACCESSOR, pair)
                } else {
                    if d.writable != Some(true) {
                        attrs |= A_READONLY;
                    }
                    (attrs, self.scratch[d.base + 1])
                }
            }
            Some((old_value, old)) => {
                let was_accessor = old & A_ACCESSOR != 0;
                let becomes_accessor = if accessor {
                    true
                } else if d.value || d.writable.is_some() {
                    false
                } else {
                    was_accessor
                };
                if old & A_FIXED != 0 {
                    let refused = d.configurable == Some(true)
                        || d.enumerable.is_some_and(|e| e == (old & A_HIDDEN != 0))
                        || becomes_accessor != was_accessor
                        || (was_accessor
                            && ((d.get && self.scratch[d.base + 2] != *ptr(old_value).add(2))
                                || (d.set && self.scratch[d.base + 3] != *ptr(old_value).add(3))))
                        || (!was_accessor
                            && old & A_READONLY != 0
                            && (d.writable == Some(true)
                                || (d.value
                                    && !Self::same_value(self.scratch[d.base + 1], old_value))));
                    if refused {
                        return Err(
                            self.type_error("redefining a property that is not configurable")
                        );
                    }
                }
                let mut attrs = old & (A_HIDDEN | A_FIXED);
                if let Some(e) = d.enumerable {
                    attrs = if e {
                        attrs & !A_HIDDEN
                    } else {
                        attrs | A_HIDDEN
                    };
                }
                if let Some(c) = d.configurable {
                    attrs = if c { attrs & !A_FIXED } else { attrs | A_FIXED };
                }
                if becomes_accessor {
                    let pair = self.new_slots(2);
                    let o = self.scratch[at];
                    let (old_value, _, _) = self.own(o, atom).unwrap();
                    let (g, s) = if was_accessor {
                        (*ptr(*old_value).add(2), *ptr(*old_value).add(3))
                    } else {
                        (UNDEF, UNDEF)
                    };
                    *ptr(pair).add(2) = if d.get { self.scratch[d.base + 2] } else { g };
                    *ptr(pair).add(3) = if d.set { self.scratch[d.base + 3] } else { s };
                    (attrs | A_ACCESSOR, pair)
                } else {
                    let readonly = match d.writable {
                        Some(w) => !w,
                        None => was_accessor || old & A_READONLY != 0,
                    };
                    if readonly {
                        attrs |= A_READONLY;
                    }
                    let v = if d.value {
                        self.scratch[d.base + 1]
                    } else if was_accessor {
                        UNDEF
                    } else {
                        old_value
                    };
                    (attrs, v)
                }
            }
        };
        let o = self.scratch[at];
        self.define(o, atom, attrs, v);
        Ok(())
    }
    /// Every own property's attributes passed through `f`, the record's
    /// shape rebuilt once.
    unsafe fn restate(&mut self, o: V, f: impl Fn(u8) -> u8) {
        let p = ptr(o);
        let keys = self.keys(*p as u32);
        let s = &self.shapes[*p as u32 as usize];
        let mut shape = self.root_shape(s.proto, s.kind, s.cap as usize);
        for (k, a) in keys {
            shape = self.transition(shape, k, f(a));
        }
        let p = ptr(o);
        *p = (*p & !0xffff_ffff) | shape as u64;
        self.epoch += 1;
    }
    /// An accessor half defined on `o` from a class or a literal.
    pub unsafe fn define_accessor(
        &mut self,
        at: usize,
        atom: u32,
        f: usize,
        getter: bool,
        enumerable: bool,
    ) -> Run<()> {
        self.make_room(64)?;
        let o = self.scratch[at];
        let hidden = if enumerable { 0 } else { A_HIDDEN };
        if let Some((slot, attrs, _)) = self.own(o, atom) {
            if attrs & A_ACCESSOR != 0 {
                *ptr(*slot).add(if getter { 2 } else { 3 }) = self.scratch[f];
                if attrs & A_HIDDEN != hidden {
                    let pair = *slot;
                    self.define(o, atom, (attrs & !A_HIDDEN) | hidden, pair);
                }
                return Ok(());
            }
        }
        let pair = self.new_slots(2);
        *ptr(pair).add(if getter { 2 } else { 3 }) = self.scratch[f];
        let o = self.scratch[at];
        self.define(o, atom, A_ACCESSOR | hidden, pair);
        Ok(())
    }

    /// The prototype of an error class, made once: under `Error.prototype`
    /// (or the object prototype, for `Error` itself), with its name, an
    /// empty message and its constructor.
    pub unsafe fn error_proto(&mut self, name: &[u8]) -> V {
        let atom = self.atom(name);
        if let Some(&(_, v)) = self.error_protos.iter().find(|e| e.0 == atom) {
            return v;
        }
        let parent = if name == b"Error" {
            self.object_proto
        } else {
            self.error_proto(b"Error")
        };
        let shape = self.root_shape(parent, K_OBJ, 4);
        let o = self.new_object(shape);
        self.error_protos.push((atom, o));
        let at = self.error_protos.len() - 1;
        let text = self.intern(name);
        let empty = self.intern(b"");
        let ctor = self.error_ctor(name);
        let (name_atom, message, constructor) =
            (self.name_atom, self.atom(b"message"), self.constructor_atom);
        let o = self.error_protos[at].1;
        self.add(o, name_atom, A_HIDDEN, text);
        self.add(o, message, A_HIDDEN, empty);
        self.add(o, constructor, A_HIDDEN, ctor);
        self.error_protos[at].1
    }
    /// The permanent constructor of an error class.
    pub unsafe fn error_ctor(&mut self, name: &[u8]) -> V {
        let atom = self.atom(name);
        if let Some(&Some(v)) = self.members.get(&(u32::MAX - 1, atom)) {
            return v;
        }
        let v = self.native_perm(crate::native::N_ERROR, atom);
        self.members.insert((u32::MAX - 1, atom), Some(v));
        v
    }
    /// An error record of class `name` with `message`.
    pub unsafe fn error_object(&mut self, name: &[u8], message: &[u8]) -> V {
        let proto = self.error_proto(name);
        let shape = self.root_shape(proto, K_OBJ, 4);
        let text = self.new_string(message);
        self.scratch.push(text);
        let o = self.new_object(shape);
        let text = self.scratch.pop().unwrap();
        let message = self.atom(b"message");
        self.add(o, message, A_HIDDEN, text);
        o
    }
}

pub const ERRORS: &[&str] = &[
    "Error",
    "TypeError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "EvalError",
    "URIError",
];

/// `Object.defineProperty(o, key, descriptor)`.
pub unsafe fn define_property(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.shaped(arg(args, argc, 0), "defineProperty")?;
    let atom = key_atom(vm, arg(args, argc, 1))?;
    let at = vm.scratch.len();
    vm.scratch.push(arg(args, argc, 0));
    let out = vm
        .descriptor(arg(args, argc, 2))
        .and_then(|d| vm.define_from(at, atom, &d));
    let o = vm.scratch[at];
    vm.scratch.truncate(at);
    out.map(|_| o)
}

/// `Object.defineProperties(o, properties)`: each own enumerable entry.
pub unsafe fn define_properties(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.shaped(arg(args, argc, 0), "defineProperties")?;
    let props = arg(args, argc, 1);
    if !is_kind(props, K_OBJ) {
        return Err(vm.leaves_out("defineProperties from a record that is not plain is left out"));
    }
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&[arg(args, argc, 0), props]);
    let keys = vm.charged_keys(*ptr(props) as u32)?;
    let mut out = Ok(());
    for (k, attrs) in keys {
        if attrs & A_HIDDEN != 0 {
            continue;
        }
        let props = vm.scratch[at + 1];
        let d = vm.get(props, k).and_then(|d| vm.descriptor(d));
        out = d.and_then(|d| vm.define_from(at, k, &d));
        if out.is_err() {
            break;
        }
    }
    let o = vm.scratch[at];
    vm.scratch.truncate(at);
    out.map(|_| o)
}

/// `Object.getOwnPropertyDescriptor(o, key)`.
pub unsafe fn own_descriptor(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    if is_obj(o) && matches!(kind_of(ptr(o)), K_NATIVE | K_BOUND | K_MAP) {
        // Their own properties, if any, are in their shapes; a built-in's
        // members are refused below.
        let atom = key_atom(vm, arg(args, argc, 1))?;
        if vm.own(arg(args, argc, 0), atom).is_none() {
            if vm.builtin_member(arg(args, argc, 0), atom)?.is_some() {
                return Err(vm.leaves_out("a built-in's property descriptor is left out"));
            }
            return Ok(UNDEF);
        }
        return Err(vm.leaves_out("a built-in record's own property descriptor is left out"));
    }
    if is_kind(o, K_ARR) {
        // An element or the length: data, the length not enumerable.
        let k = arg(args, argc, 1);
        let (v, enumerable) = match vm.key(k)? {
            Ok(i) if i < vm.array_len(o) && vm.array_get(o, i) != HOLE => {
                (vm.array_get(o, i), true)
            }
            Ok(_) => return Ok(UNDEF),
            Err(a) if a == vm.length_atom => (int(vm.array_len(o) as i32), false),
            Err(_) => {
                return Err(vm.leaves_out("a named property of an array's descriptor is left out"))
            }
        };
        vm.scratch.push(v);
        vm.make_room(32)?;
        let d = vm.plain();
        let v = vm.scratch.pop().unwrap();
        for (n, x) in [
            (&b"value"[..], v),
            (b"writable", TRUE),
            (b"enumerable", boolean(enumerable)),
            (b"configurable", boolean(enumerable)),
        ] {
            let a = vm.atom(n);
            vm.add(d, a, 0, x);
        }
        return Ok(d);
    }
    vm.shaped(o, "getOwnPropertyDescriptor")?;
    let atom = key_atom(vm, arg(args, argc, 1))?;
    if is_kind(o, K_FUN) && (atom == vm.name_atom || atom == vm.length_atom) {
        return Err(vm.leaves_out("a function's name and length as properties are left out"));
    }
    vm.make_room(64)?;
    let o = arg(args, argc, 0);
    let Some((slot, attrs, _)) = vm.own(o, atom) else {
        // A member the floor answers by name has no descriptor here.
        let realm_proto = vm.error_protos.iter().any(|e| e.1 == o);
        if realm_proto || vm.builtin_member(o, atom)?.is_some() || vm.collection_group(o).is_some()
        {
            return Err(vm.leaves_out("a built-in's property descriptor is left out"));
        }
        return Ok(UNDEF);
    };
    let v = *slot;
    let at = vm.scratch.len();
    vm.scratch.push(v);
    let d = vm.plain();
    vm.scratch.push(d);
    let names: [&[u8]; 4] = if attrs & A_ACCESSOR != 0 {
        [b"get", b"set", b"enumerable", b"configurable"]
    } else {
        [b"value", b"writable", b"enumerable", b"configurable"]
    };
    let values = if attrs & A_ACCESSOR != 0 {
        [
            *ptr(v).add(2),
            *ptr(v).add(3),
            boolean(attrs & A_HIDDEN == 0),
            boolean(attrs & A_FIXED == 0),
        ]
    } else {
        [
            v,
            boolean(attrs & A_READONLY == 0),
            boolean(attrs & A_HIDDEN == 0),
            boolean(attrs & A_FIXED == 0),
        ]
    };
    for (n, v) in names.iter().zip(values) {
        let k = vm.atom(n);
        vm.add(vm.scratch[at + 1], k, 0, v);
    }
    let d = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    Ok(d)
}

/// `Object.freeze`, `seal` and `preventExtensions`, by `level` 2, 1, 0.
unsafe fn close(vm: &mut Vm, args: *mut V, argc: usize, level: u8) -> Run<V> {
    let o = arg(args, argc, 0);
    if !is_obj(o) {
        return Ok(o);
    }
    if is_kind(o, K_ARR) && (level == 0 || vm.array_len(o) == 0) {
        return Err(vm.leaves_out("closing an array is left out"));
    }
    vm.shaped(o, "freeze")?;
    if level > 0 {
        vm.restate(o, |a| {
            let mut a = a | A_FIXED;
            if level == 2 && a & A_ACCESSOR == 0 {
                a |= A_READONLY;
            }
            a
        });
    }
    *ptr(o) |= F_NOEXT << 40;
    Ok(o)
}
pub unsafe fn freeze(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    close(vm, args, argc, 2)
}
pub unsafe fn seal(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    close(vm, args, argc, 1)
}
pub unsafe fn prevent_extensions(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    close(vm, args, argc, 0)
}
/// `Object.isFrozen`, `isSealed` and `isExtensible`.
unsafe fn closed(vm: &mut Vm, args: *mut V, argc: usize, level: u8) -> Run<bool> {
    let o = arg(args, argc, 0);
    if !is_obj(o) {
        return Ok(true);
    }
    if matches!(kind_of(ptr(o)), K_NATIVE | K_BOUND | K_MAP) {
        // The floor never closes these.
        return Ok(false);
    }
    if is_kind(o, K_ARR) && vm.array_len(o) > 0 && level > 0 {
        // The floor never closes an array's elements.
        return Ok(false);
    }
    vm.shaped(o, "isFrozen")?;
    if *ptr(o) & (F_NOEXT << 40) == 0 {
        return Ok(false);
    }
    Ok(vm.charged_keys(*ptr(o) as u32)?.iter().all(|&(_, a)| {
        level == 0 || (a & A_FIXED != 0 && (level == 1 || a & (A_READONLY | A_ACCESSOR) != 0))
    }))
}
pub unsafe fn is_frozen(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    closed(vm, args, argc, 2).map(boolean)
}
pub unsafe fn is_sealed(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    closed(vm, args, argc, 1).map(boolean)
}
pub unsafe fn is_extensible(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    if !is_obj(o) {
        return Ok(FALSE);
    }
    closed(vm, args, argc, 0).map(|c| boolean(!c))
}
/// `Object.getOwnPropertyNames(o)`: its own string keys, in order.
pub unsafe fn own_names(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let o = arg(args, argc, 0);
    vm.shaped(o, "getOwnPropertyNames")?;
    if is_kind(o, K_FUN) {
        return Err(vm.leaves_out("a function's own names are left out"));
    }
    let keys = vm.charged_keys(*ptr(o) as u32)?;
    vm.make_room(16 + keys.len())?;
    let mut items = vec![];
    for (k, _) in keys {
        let v = vm.atom_values[k as usize];
        if is_str(v) && kind_of(ptr(v)) == K_STR && vm.bytes(v).first() != Some(&0) {
            items.push(v);
        }
    }
    Ok(vm.array_from(&items))
}
/// `\0accessor(object, key, function, getter, enumerable)`.
pub unsafe fn accessor(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    vm.shaped(arg(args, argc, 0), "an accessor")?;
    let atom = key_atom(vm, arg(args, argc, 1))?;
    let at = vm.scratch.len();
    vm.scratch
        .extend_from_slice(&[arg(args, argc, 0), arg(args, argc, 2)]);
    let getter = arg(args, argc, 3) == TRUE;
    let enumerable = arg(args, argc, 4) == TRUE;
    let out = vm.define_accessor(at, atom, at + 1, getter, enumerable);
    vm.scratch.truncate(at);
    out.map(|_| UNDEF)
}
