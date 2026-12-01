//! Built-ins and compiler helpers of the third tranche: bound functions,
//! symbols, `for-in` keys, the rest of an iterator, member names, class
//! initializers, `Object.prototype.toString` and code points.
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

/// `f.bind(receiver, ...arguments)`.
pub unsafe fn bind(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !is_obj(this) || !matches!(kind_of(ptr(this)), K_FUN | K_NATIVE | K_BOUND) {
        return Err(vm.type_error("bind of a value that is not a function"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    vm.make_room(16 + argc)?;
    let extra = if argc > 1 {
        let items = std::slice::from_raw_parts(args.add(1), argc - 1).to_vec();
        vm.array_from(&items)
    } else {
        UNDEF
    };
    vm.scratch.push(extra);
    let target = vm.scratch[at];
    let proto = vm.proto_of(target);
    let shape = vm.root_shape(proto, K_BOUND, 0);
    let p = vm.alloc(5);
    *p = header(shape, K_BOUND, 0, 0);
    *p.add(1) = UNDEF;
    *p.add(2) = vm.scratch[at];
    *p.add(3) = arg(args, argc, 0);
    *p.add(4) = vm.scratch[at + 1];
    vm.scratch.truncate(at);
    Ok(obj(p))
}

impl Vm {
    /// A symbol in the permanent area under a fresh atom.
    unsafe fn perm_symbol(&mut self, description: V) -> V {
        let atom = self.atom_values.len() as u32;
        let p = self.perm_top;
        self.perm_top = p.add(2);
        *p = header(atom + 1, K_SYM, 0, 0);
        *p.add(1) = description;
        self.atom_values.push(strv(p));
        strv(p)
    }
}

/// `Symbol(description)`.
pub unsafe fn symbol(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let d = arg(args, argc, 0);
    let description = if d == UNDEF {
        UNDEF
    } else {
        let text = vm.to_text(d)?;
        vm.intern(&text)
    };
    Ok(vm.perm_symbol(description))
}

/// `Symbol.for(key)`: one symbol a key, for the realm's life.
pub unsafe fn symbol_for(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let text = vm.to_text(arg(args, argc, 0))?;
    let key = vm.intern(&text);
    let atom = vm.atom_of(key);
    if let Some(&Some(v)) = vm.members.get(&(crate::native::REGISTRY, atom)) {
        return Ok(v);
    }
    let s = vm.perm_symbol(key);
    vm.members.insert((crate::native::REGISTRY, atom), Some(s));
    Ok(s)
}

/// `\0forIn(source)`: the enumerable string keys of the value and its
/// prototypes, each once, as an array the loop steps natively.
pub unsafe fn for_in(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let source = arg(args, argc, 0);
    let mut keys: Vec<V> = vec![];
    let mut seen = std::collections::HashSet::new();
    if is_str(source) && kind_of(ptr(source)) == K_STR {
        let n = crate::wtf8::unit_count(vm.bytes(source));
        for i in 0..n {
            vm.visit(1)?;
            let k = vm.intern(i.to_string().as_bytes());
            keys.push(k);
        }
    } else if is_obj(source) {
        let mut o = source;
        while is_obj(o) {
            vm.visit(1)?;
            let kind = kind_of(ptr(o));
            if kind == K_ARR {
                for i in 0..vm.array_len(o) {
                    vm.visit(1)?;
                    if vm.array_get(o, i) != HOLE {
                        let k = vm.intern(i.to_string().as_bytes());
                        if seen.insert(vm.atom_of(k)) {
                            keys.push(k);
                        }
                    }
                }
            } else if !matches!(kind, K_OBJ | K_FUN | K_NATIVE | K_GEN | K_BOUND) {
                return Err(vm.leaves_out("for-in over a record that is not plain is left out"));
            }
            for (k, attrs) in vm.charged_keys(*ptr(o) as u32)? {
                let name = vm.atom_values[k as usize];
                if !(is_str(name) && kind_of(ptr(name)) == K_STR)
                    || vm.bytes(name).first() == Some(&0)
                {
                    continue;
                }
                // A shadowing property hides an inherited one either way.
                if seen.insert(k) && attrs & A_HIDDEN == 0 {
                    keys.push(name);
                }
            }
            o = vm.proto_of(o);
        }
    }
    vm.make_room(16 + keys.len())?;
    Ok(vm.array_from(&keys))
}

/// `\0iteratorRest(record)`: what remains of an iterator, as an array.
pub unsafe fn iterator_rest(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let record = arg(args, argc, 0);
    let p = ptr(record);
    let iterator = *p.add(2);
    vm.make_room(16)?;
    let out = vm.new_array(0);
    let at = vm.scratch.len();
    vm.scratch.push(out);
    let mut result = Ok(());
    if *ptr(*args).add(4) != TRUE {
        if is_kind(iterator, K_ARR) {
            let p = ptr(*args);
            let from = as_int(*p.add(3)) as usize;
            let n = vm.array_len(*p.add(2));
            vm.make_room(16 + n)?;
            for i in from..n {
                let p = ptr(*args);
                let v = vm.array_get(*p.add(2), i);
                vm.array_push(vm.scratch[at], if v == HOLE { UNDEF } else { v });
            }
            let p = ptr(*args);
            *p.add(3) = int(n as i32);
            *p.add(4) = TRUE;
        } else {
            loop {
                let p = ptr(*args);
                let out = match vm.call(*p.add(3), *p.add(2), &[]) {
                    Ok(o) => o,
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                };
                if !is_obj(out) {
                    result = Err(vm.type_error("an iterator result that is not an object"));
                    break;
                }
                vm.scratch.push(out);
                let done = vm.get(out, vm.done_atom);
                let done = match done {
                    Ok(d) => vm.truthy(d),
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                };
                let out = vm.scratch.pop().unwrap();
                if done {
                    *ptr(*args).add(4) = TRUE;
                    break;
                }
                match vm.get(out, vm.value_atom) {
                    Ok(v) => {
                        vm.scratch.push(v);
                        if let Err(e) = vm.make_room(16) {
                            result = Err(e);
                            break;
                        }
                        let v = vm.scratch.pop().unwrap();
                        vm.array_push(vm.scratch[at], v);
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
        }
    }
    let out = vm.scratch[at];
    vm.scratch.truncate(at);
    result.map(|_| out)
}

/// `\0memberName(function, key, kind)`: a method's name, `get ` or `set `
/// before an accessor's.
pub unsafe fn member_name(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let (f, key, kind) = (arg(args, argc, 0), arg(args, argc, 1), arg(args, argc, 2));
    if !is_kind(f, K_FUN) {
        return Ok(f);
    }
    let mut text = match kind {
        k if k == int(1) => b"get ".to_vec(),
        k if k == int(2) => b"set ".to_vec(),
        _ => vec![],
    };
    if is_str(key) && kind_of(ptr(key)) == K_SYM {
        let d = *ptr(key).add(1);
        if is_str(d) {
            text.push(b'[');
            text.extend_from_slice(vm.bytes(d));
            text.push(b']');
        }
    } else {
        text.extend(vm.to_text(key)?);
    }
    let name = vm.intern(&text);
    let f = arg(args, argc, 0);
    *ptr(f).add(FUN_NAME) = name;
    // A `name` made already (a generator's `prototype` makes it) is the
    // function's own, and takes the name too.
    if let Some((slot, _, _)) = vm.own(f, vm.name_atom) {
        *slot = name;
    }
    Ok(f)
}

/// `\0classInitializer(class, fields)`: the function each construction
/// runs to define the instance's fields.
pub unsafe fn class_initializer(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let class = arg(args, argc, 0);
    if !is_kind(class, K_FUN) {
        return Err(vm.leaves_out("fields of a class that is not a closure are left out"));
    }
    vm.make_room(64)?;
    let (class, f) = (arg(args, argc, 0), arg(args, argc, 1));
    vm.define(class, vm.init_atom, A_HIDDEN, f);
    Ok(class)
}

/// `Object.prototype.toString`, for a receiver with no `Symbol.toStringTag`.
pub unsafe fn object_to_string(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let tag: &[u8] = if this == UNDEF {
        b"Undefined"
    } else if this == NULL {
        b"Null"
    } else if is_num(this) {
        b"Number"
    } else if this >> 48 == T_BOOL >> 48 {
        b"Boolean"
    } else if is_str(this) && kind_of(ptr(this)) == K_STR {
        b"String"
    } else if !is_obj(this) {
        return Err(vm.leaves_out("the text of a symbol's record is left out"));
    } else {
        let tag_atom = vm.atom(b"\0Symbol.toStringTag");
        // A tag on the chain, or a built-in's (`Promise`, `Math`) or its
        // refusal; a tag that is not text is no tag.
        let tag = match vm.find(this, tag_atom) {
            Some((_, _, attrs, _)) if attrs & A_ACCESSOR != 0 => {
                return Err(vm.leaves_out("a toStringTag getter is left out"))
            }
            Some((_, slot, _, _)) => Some(*slot),
            None => vm.builtin_member(this, tag_atom)?,
        };
        if let Some(tag) = tag {
            if is_str(tag) && kind_of(ptr(tag)) == K_STR {
                let mut text = b"[object ".to_vec();
                text.extend_from_slice(vm.bytes(tag));
                text.push(b']');
                return Ok(vm.intern(&text));
            }
        }
        match kind_of(ptr(this)) {
            K_ARR => b"Array",
            K_FUN | K_NATIVE | K_BOUND => b"Function",
            K_OBJ if vm.is_date(this) => b"Date",
            K_OBJ if vm.is_regexp(this) => b"RegExp",
            K_OBJ if vm.unwrapped(this) != this => {
                // A wrapper's internal slot names its class.
                let v = vm.unwrapped(this);
                if is_num(v) {
                    b"Number"
                } else if v >> 48 == T_BOOL >> 48 {
                    b"Boolean"
                } else if is_str(v) && kind_of(ptr(v)) == K_STR {
                    b"String"
                } else {
                    b"Object"
                }
            }
            K_OBJ => {
                let error = vm.error_proto(b"Error");
                let mut o = vm.proto_of(this);
                let mut is_error = false;
                while is_obj(o) {
                    vm.visit(1)?;
                    is_error |= o == error;
                    o = vm.proto_of(o);
                }
                if is_error {
                    b"Error"
                } else {
                    b"Object"
                }
            }
            _ => b"Object",
        }
    };
    let mut text = b"[object ".to_vec();
    text.extend_from_slice(tag);
    text.push(b']');
    Ok(vm.intern(&text))
}

/// `String.fromCharCode` and `String.fromCodePoint`.
pub unsafe fn from_code_point(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let mut units = vec![];
    for i in 0..argc {
        let n = vm.to_number(*args.add(i))?;
        if n.fract() != 0. || !(0. ..=1114111.).contains(&n) {
            return Err(vm.type_error("RangeError: an invalid code point"));
        }
        let c = n as u32;
        if c >= 0x10000 {
            let c = c - 0x10000;
            units.push(0xd800 + (c >> 10) as u16);
            units.push(0xdc00 + (c & 0x3ff) as u16);
        } else {
            units.push(c as u16);
        }
    }
    from_units(vm, &units)
}
pub unsafe fn from_char_code(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let mut units = vec![];
    for i in 0..argc {
        units.push(vm.to_int32(*args.add(i))? as u16);
    }
    from_units(vm, &units)
}
unsafe fn from_units(vm: &mut Vm, units: &[u16]) -> Run<V> {
    let text = crate::wtf8::from_units(units);
    vm.make_room(4 + text.len() / 8)?;
    Ok(vm.new_string(&text))
}

/// `ArrayHole`: an elision in an array literal.
pub unsafe fn array_hole(vm: &mut Vm, a: usize) -> Run<()> {
    vm.make_room(16)?;
    let arr = *vm.regs.add(a);
    if !is_kind(arr, K_ARR) {
        return Err(vm.type_error("an elision in a value that is not an array"));
    }
    vm.array_push(arr, HOLE);
    Ok(())
}

/// `Object.prototype.propertyIsEnumerable(key)`.
pub unsafe fn property_is_enumerable(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let key = arg(args, argc, 0);
    if !is_obj(this) {
        return Err(vm.leaves_out("propertyIsEnumerable of a primitive is left out"));
    }
    if is_kind(this, K_ARR) {
        if let Ok(i) = vm.key(key)? {
            return Ok(boolean(
                i < vm.array_len(this) && vm.array_get(this, i) != HOLE,
            ));
        }
    }
    let atom = crate::forms::key_atom(vm, key)?;
    let this = if is_obj(this) { this } else { UNDEF };
    Ok(boolean(
        vm.own(this, atom)
            .is_some_and(|(_, attrs, _)| attrs & A_HIDDEN == 0),
    ))
}

impl Vm {
    /// The prototype of array iterators, made once and kept with the
    /// error prototypes as a root.
    pub unsafe fn array_iterator_proto(&mut self) -> V {
        if self.iterator_proto_atom == u32::MAX {
            self.iterator_proto_atom = self.atom(b"%ArrayIteratorPrototype%");
        }
        let atom = self.iterator_proto_atom;
        if let Some(&(_, v)) = self.error_protos.iter().find(|e| e.0 == atom) {
            return v;
        }
        let parent = self.collection_proto(b"Iterator");
        let shape = self.root_shape(parent, K_OBJ, 4);
        let o = self.new_object(shape);
        self.error_protos.push((atom, o));
        let at = self.error_protos.len() - 1;
        let next_id = crate::native::carried(b"arrayIterator.next");
        let next_name = self.atom(b"arrayIterator.next");
        let next = self.native_perm(next_id, next_name);
        let same_id = crate::native::carried(b"global.\0iteratorIdentity");
        let same_name = self.atom(b"global.\0iteratorIdentity");
        let same = self.native_perm(same_id, same_name);
        let (next_atom, iterator_atom) = (self.next_atom, self.iterator_atom);
        self.add(self.error_protos[at].1, next_atom, A_HIDDEN, next);
        self.add(self.error_protos[at].1, iterator_atom, A_HIDDEN, same);
        self.error_protos[at].1
    }
    /// An iterator over `array` from `index`: of values, keys or entries
    /// by `kind` 0, 1, 2.
    pub unsafe fn array_iterator(&mut self, array: V, index: i32, kind: i32) -> Run<V> {
        self.scratch.push(array);
        let made = self.make_room(32);
        let array = self.scratch.pop().unwrap();
        made?;
        self.scratch.push(array);
        let proto = self.array_iterator_proto();
        let shape = self.root_shape(proto, K_OBJ, 4);
        let o = self.new_object(shape);
        let array = self.scratch.pop().unwrap();
        let (a, i, k) = (
            self.atom(b"\0array"),
            self.atom(b"\0index"),
            self.atom(b"\0kind"),
        );
        self.add(o, a, A_HIDDEN, array);
        self.add(o, i, A_HIDDEN, int(index));
        self.add(o, k, A_HIDDEN, int(kind));
        Ok(o)
    }
}
/// `%TypedArray%.prototype.values`, `keys` and `entries`: the array
/// iterator over a typed array, which reads its length at each step.
pub unsafe fn typed_values(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    typed_iterate(vm, this, 0)
}
pub unsafe fn typed_keys(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    typed_iterate(vm, this, 1)
}
pub unsafe fn typed_entries(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    typed_iterate(vm, this, 2)
}
unsafe fn typed_iterate(vm: &mut Vm, this: V, kind: i32) -> Run<V> {
    match vm.view(this) {
        Some(v) if !v.out => vm.array_iterator(this, 0, kind),
        Some(_) => Err(vm.type_error("iterating a typed array that is out of bounds")),
        None => Err(vm.type_error("a typed-array method on a value that is not a typed array")),
    }
}
unsafe fn iterate(vm: &mut Vm, this: V, kind: i32) -> Run<V> {
    if !is_kind(this, K_ARR) {
        return Err(vm.leaves_out("iterating an array-like that is not an array is left out"));
    }
    vm.array_iterator(this, 0, kind)
}
pub unsafe fn array_values(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    iterate(vm, this, 0)
}
pub unsafe fn array_keys(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    iterate(vm, this, 1)
}
pub unsafe fn array_entries(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    iterate(vm, this, 2)
}
/// `%ArrayIteratorPrototype%.next`.
pub unsafe fn array_iterator_next(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    let (a, i, k) = (vm.atom(b"\0array"), vm.atom(b"\0index"), vm.atom(b"\0kind"));
    let fields = if is_obj(this) {
        match (vm.own(this, a), vm.own(this, i), vm.own(this, k)) {
            (Some(x), Some(y), Some(z)) => Some((x.0, y.0, *z.0)),
            _ => None,
        }
    } else {
        None
    };
    let Some((array_slot, index_slot, kind)) = fields else {
        return Err(vm.type_error("next of a value that is not an array iterator"));
    };
    // Room first: a collection moves the iterator, so its slots are found
    // again on the record as it is after.
    vm.scratch.push(this);
    let room = vm.make_room(16);
    let this = vm.scratch.pop().unwrap();
    room?;
    let (array_slot, index_slot) = {
        let _ = (array_slot, index_slot);
        (vm.own(this, a).unwrap().0, vm.own(this, i).unwrap().0)
    };
    let array = *array_slot;
    let index = as_int(*index_slot);
    if is_kind(array, K_OBJ) {
        // A typed array: its length now, and its element read as a read is.
        let Some(view) = vm.view(array) else {
            return Err(vm.leaves_out("iterating an array-like that is not an array is left out"));
        };
        if view.out {
            return Err(vm.type_error("iterating a typed array that is out of bounds"));
        }
        if index as usize >= view.length {
            *array_slot = UNDEF;
            return Ok(crate::generator::result(vm, UNDEF, true));
        }
        *index_slot = int(index + 1);
        let value = if as_int(kind) == 1 {
            int(index)
        } else {
            vm.get_elem(array, int(index))?
        };
        let value = if as_int(kind) == 2 {
            vm.scratch.push(value);
            let made = vm.make_room(16);
            let value = vm.scratch.pop().unwrap();
            made?;
            vm.array_from(&[int(index), value])
        } else {
            value
        };
        vm.scratch.push(value);
        let made = vm.make_room(8);
        let value = vm.scratch.pop().unwrap();
        made?;
        return Ok(crate::generator::result(vm, value, false));
    }
    if !is_kind(array, K_ARR) || index as usize >= vm.array_len(array) {
        *array_slot = UNDEF;
        return Ok(crate::generator::result(vm, UNDEF, true));
    }
    *index_slot = int(index + 1);
    let value = match as_int(kind) {
        1 => int(index),
        k => {
            let v = vm.array_get(array, index as usize);
            let v = if v == HOLE { UNDEF } else { v };
            if k == 2 {
                vm.array_from(&[int(index), v])
            } else {
                v
            }
        }
    };
    vm.scratch.push(value);
    let made = vm.make_room(8);
    let value = vm.scratch.pop().unwrap();
    made?;
    Ok(crate::generator::result(vm, value, false))
}

/// A string's code points, each as a string: a lone surrogate as itself.
pub unsafe fn code_points(vm: &mut Vm, s: V) -> Vec<V> {
    let units = crate::wtf8::units(vm.bytes(s));
    let mut out = vec![];
    let mut i = 0;
    while i < units.len() {
        let pair = (0xd800..0xdc00).contains(&units[i])
            && units
                .get(i + 1)
                .is_some_and(|u| (0xdc00..0xe000).contains(u));
        let n = if pair { 2 } else { 1 };
        out.push(vm.intern(&crate::wtf8::from_units(&units[i..i + n])));
        i += n;
    }
    out
}
/// A string's iterator: its code points, stepped as an array's values.
pub unsafe fn string_iterator(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
    if !(is_str(this) && kind_of(ptr(this)) == K_STR) {
        return Err(vm.leaves_out("a string iterator of a value that is not a string"));
    }
    let items = code_points(vm, this);
    vm.make_room(16 + items.len())?;
    let array = vm.array_from(&items);
    vm.array_iterator(array, 0, 0)
}

impl Vm {
    /// The prototype a collection class's instances take, by its name.
    pub unsafe fn collection_proto(&mut self, name: &[u8]) -> V {
        let mut key = b"%".to_vec();
        key.extend_from_slice(name);
        let atom = self.atom(&key);
        if let Some(&(_, v)) = self.error_protos.iter().find(|e| e.0 == atom) {
            return v;
        }
        // Each typed array's prototype is under %TypedArray.prototype%.
        let parent = if crate::typed::type_of(name).is_some() {
            self.collection_proto(b"TypedArray")
        } else {
            self.object_proto
        };
        let shape = self.root_shape(parent, K_OBJ, 4);
        let o = self.new_object(shape);
        *ptr(o) |= F_REALM << 40;
        self.error_protos.push((atom, o));
        let at = self.error_protos.len() - 1;
        // Its constructor is the class's permanent record.
        if name != b"TypedArray" && name != b"AsyncGenerator" {
            let ctor = self.core_global(name);
            let c = self.constructor_atom;
            self.add(self.error_protos[at].1, c, A_HIDDEN, ctor);
        }
        // Members `Object.prototype` already keeps are made here too, or
        // they would hide this prototype's own of the same names.
        let o = self.error_protos[at].1;
        let _ = self.complete_prototype(o);
        self.error_protos[at].1
    }
    /// The group a collection's methods are found in: the name of the
    /// class whose prototype is on its chain.
    pub unsafe fn collection_group(&mut self, recv: V) -> Option<&'static [u8]> {
        // Only the realm's class prototypes carry the flag, so a plain
        // record's chain costs a test a step.
        let mut o = self.proto_of(recv);
        while is_obj(o) {
            if *ptr(o) & (F_REALM << 40) != 0 {
                // %IteratorPrototype% is above the generators' and array
                // iterators' own methods: it names no collection.
                match self.realm_group(o, true) {
                    Some(b"iterator") => {}
                    g => return g,
                }
            }
            o = self.proto_of(o);
        }
        None
    }
    /// The group of methods a realm class prototype holds: with `kinds`,
    /// each typed array's prototype answers the typed array methods.
    pub unsafe fn realm_group(&mut self, o: V, kinds: bool) -> Option<&'static [u8]> {
        {
            {
                let atom = self.error_protos.iter().find(|e| e.1 == o)?.0;
                let name = self.bytes(self.atom_values[atom as usize]).to_vec();
                if !kinds && crate::typed::type_of(&name[1..]).is_some() {
                    return None;
                }
                return Some(match &name[1..] {
                    b"Map" => b"map",
                    b"Iterator" => b"iterator",
                    b"DataView" => b"dataView",
                    b"Number" => b"number",
                    b"Boolean" => b"boolean",
                    b"BigInt" => b"bigint",
                    b"Symbol" => b"symbol",
                    b"Set" => b"set",
                    b"WeakMap" => b"weakMap",
                    b"WeakSet" => b"weakSet",
                    b"Promise" => b"promise",
                    b"RegExp" => b"regexp",
                    b"Date" => b"date",
                    b"AsyncGenerator" => b"asyncGenerator",
                    b"ArrayBuffer" => b"arrayBuffer",
                    b"TypedArray" => b"typed-array",
                    n if crate::typed::type_of(n).is_some() => b"typed-array",
                    _ => return None,
                });
            }
        }
    }
}

/// `Object(v)` called: a record is itself; `undefined` and `null` make an
/// empty record; a primitive's wrapper is left out.
pub unsafe fn object_call(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    let v = arg(args, argc, 0);
    if is_obj(v) {
        return Ok(v);
    }
    if v == UNDEF || v == NULL {
        vm.make_room(16)?;
        return Ok(vm.plain());
    }
    vm.wrapper(v)
}

impl Vm {
    /// A primitive's wrapper record: a plain record under its class's
    /// prototype holding the primitive in a hidden fixed property; a
    /// string's also has its indices and length.
    pub unsafe fn wrapper(&mut self, prim: V) -> Result<V, V> {
        let class: &[u8] = if is_num(prim) {
            b"Number"
        } else if prim >> 48 == T_BOOL >> 48 {
            b"Boolean"
        } else if crate::bigints::is_big(prim) {
            b"BigInt"
        } else if is_str(prim) && kind_of(ptr(prim)) == K_STR {
            b"String"
        } else {
            b"Symbol"
        };
        let units: Vec<u16> = if class == b"String" {
            self.code_units(prim)?
        } else {
            vec![]
        };
        let at = self.scratch.len();
        self.scratch.push(prim);
        let out = (|| {
            self.make_room(32 + 4 * units.len())?;
            let proto = match class {
                b"String" => self.string_proto,
                _ => {
                    // The prototype is made, and kept for primitives, here.
                    let ctor = self.core_global(class);
                    let p = self.atom(b"prototype");
                    self.get(ctor, p)?
                }
            };
            let shape = self.root_shape(proto, K_OBJ, 4);
            let o = self.new_object(shape);
            self.scratch.push(o);
            let key = self.atom(b"\0primitive");
            self.add(o, key, A_HIDDEN | A_READONLY | A_FIXED, self.scratch[at]);
            for (i, u) in units.iter().enumerate() {
                let c = self.intern(&crate::wtf8::from_units(&[*u]));
                let k = self.atom(i.to_string().as_bytes());
                self.add(self.scratch[at + 1], k, A_READONLY | A_FIXED, c);
            }
            if !units.is_empty() || class == b"String" {
                let length = self.length_atom;
                let n = int(units.len() as i32);
                self.add(
                    self.scratch[at + 1],
                    length,
                    A_HIDDEN | A_READONLY | A_FIXED,
                    n,
                );
            }
            Ok(self.scratch[at + 1])
        })();
        self.scratch.truncate(at);
        out
    }
    /// The primitive a wrapper holds, or the value itself. `Number`,
    /// `Boolean` and `String` prototypes are wrappers of `0`, `false` and
    /// the empty string.
    pub unsafe fn unwrapped(&mut self, v: V) -> V {
        if is_obj(v) && v == self.prim_protos[0] {
            return int(0);
        }
        if is_obj(v) && v == self.prim_protos[1] {
            return FALSE;
        }
        if is_obj(v) && v == self.string_proto {
            return self.intern(b"");
        }
        if is_kind(v, K_OBJ) {
            let key = self.atom(b"\0primitive");
            if let Some((slot, _, _)) = self.own(v, key) {
                return *slot;
            }
        }
        v
    }
}

/// `Boolean.prototype.valueOf` and `toString`.
pub unsafe fn boolean_value_of(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Result<V, V> {
    let this = vm.unwrapped(this);
    if this >> 48 != T_BOOL >> 48 {
        return Err(vm.type_error("Boolean.prototype.valueOf of a value that is not a boolean"));
    }
    Ok(this)
}
pub unsafe fn boolean_to_string(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Result<V, V> {
    let b = boolean_value_of(vm, this, args, argc)?;
    Ok(vm.intern(if b == TRUE { b"true" } else { b"false" }))
}

/// `Function.prototype.toString`: a closure's source text, or a built-in's
/// `function name() { [native code] }`.
pub unsafe fn function_to_string(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Result<V, V> {
    if !is_obj(this) || !matches!(kind_of(ptr(this)), K_FUN | K_NATIVE | K_BOUND) {
        return Err(vm.type_error("Function.prototype.toString of a value that is not a function"));
    }
    if is_kind(this, K_FUN) {
        let body = *ptr(this).add(FUN_BODY) as *const Body;
        let source = (*body).source;
        if is_str(source) && kind_of(ptr(source)) == K_STR {
            return Ok(source);
        }
    }
    let name = if is_kind(this, K_NATIVE) {
        let full = vm.bytes(*ptr(this).add(3)).to_vec();
        full.rsplit(|&c| c == b'.').next().unwrap_or(&[]).to_vec()
    } else {
        vec![]
    };
    let mut text = b"function ".to_vec();
    text.extend_from_slice(&name);
    text.extend_from_slice(b"() { [native code] }");
    vm.make_room(4 + text.len() / 8)?;
    Ok(vm.new_string(&text))
}
