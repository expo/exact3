//! Starting from another realm's state. A program whose initialiser needs
//! built-ins this interpreter leaves out is initialised by `js/vm`, whose
//! reachable heap is then rebuilt here record by record: the timed calls
//! run on this heap alone.
use crate::heap::*;
use crate::value::*;
use exact_js_vm::carry::{Carried, CarriedKind as CK, Carry};

fn property(c: &Carry, of: Carried, name: &[u8]) -> Carried {
    let Carried::Record(i) = of else {
        return Carried::Undefined;
    };
    for (k, v, _) in &c.records[i as usize].properties {
        if let Carried::Record(k) = k {
            let key = &c.records[*k as usize];
            if key.kind == CK::Text && key.text == name {
                return *v;
            }
        }
    }
    Carried::Undefined
}

struct Adopt<'a> {
    c: &'a Carry,
    made: Vec<V>,
}

impl Adopt<'_> {
    fn value(&self, v: Carried) -> V {
        match v {
            Carried::Undefined => UNDEF,
            Carried::Null => NULL,
            Carried::Hole => HOLE,
            Carried::Bool(b) => boolean(b),
            Carried::Number(n) => num(n),
            Carried::Record(i) => self.made[i as usize],
        }
    }
    /// Whether a carried map or set was a weak one: a method its prototype
    /// holds is a weak collection's built-in.
    fn weak(&self, r: &exact_js_vm::carry::CarriedRecord) -> bool {
        let Carried::Record(p) = r.proto else {
            return false;
        };
        self.c.records[p as usize]
            .properties
            .iter()
            .any(|(_, v, _)| match v {
                Carried::Record(q) => {
                    let m = &self.c.records[*q as usize];
                    matches!(m.kind, CK::Builtin)
                        && (m.text.starts_with(b"weakMap.") || m.text.starts_with(b"weakSet."))
                }
                _ => false,
            })
    }
    /// Makes a record, its prototype first, with its slots empty.
    unsafe fn make(&mut self, vm: &mut Vm, i: usize) {
        if self.made[i] != HOLE {
            return;
        }
        let c = self.c;
        let r = &c.records[i];
        if let Carried::Record(p) = r.proto {
            self.make(vm, p as usize);
        }
        let proto = self.value(r.proto);
        let function = |vm: &mut Vm, of: &exact_js_vm::carry::CarriedRecord, flags: u64| {
            let body: *const Body = &**vm
                .bodies
                .iter()
                .find(|b| b.index == of.function)
                .expect("a function of the program");
            let constructs = of.properties.len() > 2;
            let f = vm.new_function(body, of.words.len(), constructs as u64);
            // Its properties are carried: none is made on first use.
            *ptr(f) |= (flags | F_OWN) << 40;
            f
        };
        let v = match r.kind {
            CK::Text | CK::Symbol => unreachable!(),
            CK::Array => {
                let a = vm.new_array(r.words.len());
                if proto != vm.array_proto {
                    vm.set_proto(a, proto);
                }
                a
            }
            CK::Function => {
                let f = function(vm, r, 0);
                if proto != vm.function_proto {
                    vm.set_proto(f, proto);
                }
                f
            }
            CK::Class => {
                let derived = matches!(r.words.get(1), Some(Carried::Record(_)));
                let flags = F_CLASS | F_CTOR | if derived { F_DERIVED } else { 0 };
                let f = match r.words.first() {
                    Some(Carried::Record(ctor))
                        if c.records[*ctor as usize].kind == CK::Function =>
                    {
                        function(vm, &c.records[*ctor as usize], flags)
                    }
                    _ => {
                        let f = vm.new_function(vm.empty_body, 0, 1);
                        *ptr(f) |= (flags | F_OWN) << 40;
                        f
                    }
                };
                if proto != vm.function_proto {
                    vm.set_proto(f, proto);
                }
                f
            }
            CK::Bound => {
                let shape = vm.root_shape(proto, K_BOUND, 0);
                let p = vm.alloc(5);
                *p = header(shape, K_BOUND, 0, 0);
                for k in 1..5 {
                    *p.add(k) = UNDEF;
                }
                obj(p)
            }
            CK::Map | CK::Set => {
                let shape = vm.root_shape(proto, K_MAP, 0);
                let m = vm.new_object(shape);
                *ptr(m).add(3) = int(0);
                if matches!(r.kind, CK::Set) {
                    *ptr(m) |= crate::builtins::F_SET << 40;
                }
                // js/vm carries a weak collection as a map or a set; its
                // prototype's methods say which it was.
                if self.weak(r) {
                    *ptr(m) |= crate::builtins::F_WEAK << 40;
                }
                m
            }
            CK::Cell => vm.new_cell(UNDEF),
            CK::Accessor => vm.new_slots(2),
            CK::Builtin => {
                let id = crate::native::carried(&r.text);
                let name = vm.atom(&r.text);
                let f = vm.native_object(id, name);
                if proto != vm.function_proto {
                    vm.set_proto(f, proto);
                }
                f
            }
            CK::Object | CK::Other => {
                let shape = vm.root_shape(proto, K_OBJ, r.properties.len().max(1));
                vm.new_object(shape)
            }
        };
        if !r.extensible && is_obj(v) && !matches!(r.kind, CK::Cell | CK::Accessor) {
            *ptr(v) |= F_NOEXT << 40;
        }
        self.made[i] = v;
    }
    /// Fills a made record's slots.
    unsafe fn fill(&mut self, vm: &mut Vm, i: usize) {
        let c = self.c;
        let r = &c.records[i];
        let v = self.made[i];
        match r.kind {
            CK::Text | CK::Symbol => return,
            CK::Array => {
                for &e in &r.words {
                    vm.array_push(v, self.value(e));
                }
            }
            CK::Function => {
                for (k, &w) in r.words.iter().enumerate() {
                    *ptr(v).add(FUN_UPVALUES + k) = self.value(w);
                }
            }
            CK::Class => {
                if let Some(Carried::Record(ctor)) = r.words.first() {
                    let ctor = &c.records[*ctor as usize];
                    if ctor.kind == CK::Function {
                        for (k, &w) in ctor.words.iter().enumerate() {
                            *ptr(v).add(FUN_UPVALUES + k) = self.value(w);
                        }
                    }
                }
            }
            CK::Bound => {
                *ptr(v).add(2) = self.value(r.words[0]);
                *ptr(v).add(3) = self.value(r.words[1]);
                if r.words.len() > 2 {
                    let rest: Vec<V> = r.words[2..].iter().map(|&w| self.value(w)).collect();
                    let extra = vm.array_from(&rest);
                    *ptr(v).add(4) = extra;
                }
            }
            CK::Map | CK::Set => {
                // A set is a map of its members to themselves.
                let step = if r.kind == CK::Map { 2 } else { 1 };
                for pair in r.words.chunks(step) {
                    let (k, x) = (self.value(pair[0]), self.value(pair[step - 1]));
                    crate::builtins::map_put(vm, v, k, x);
                }
            }
            CK::Cell => {
                *ptr(v).add(1) = r.words.first().map_or(UNDEF, |&w| self.value(w));
                return;
            }
            CK::Accessor => {
                for (k, &w) in r.words.iter().take(2).enumerate() {
                    *ptr(v).add(2 + k) = self.value(w);
                }
                return;
            }
            CK::Builtin | CK::Object | CK::Other => {}
        }
        // A record that takes no more properties takes these first.
        let closed = *ptr(v) & (F_NOEXT << 40);
        *ptr(v) &= !(F_NOEXT << 40);
        for &(key, value, flags) in &r.properties {
            let Carried::Record(_) = key else { continue };
            let atom = vm.atom_of(self.value(key));
            let accessor =
                matches!(value, Carried::Record(a) if c.records[a as usize].kind == CK::Accessor);
            let mut attrs = 0;
            if accessor {
                attrs |= A_ACCESSOR;
            } else if flags & 1 == 0 {
                attrs |= A_READONLY;
            }
            if flags & 2 == 0 {
                attrs |= A_HIDDEN;
            }
            if flags & 4 == 0 {
                attrs |= A_FIXED;
            }
            vm.add(v, atom, attrs, self.value(value));
        }
        *ptr(v) |= closed;
        if let (CK::Class, Some(Carried::Record(init))) = (r.kind, r.words.get(3)) {
            vm.add(v, vm.init_atom, A_HIDDEN, self.made[*init as usize]);
        }
    }
}

impl Vm {
    /// Takes the state `carry` describes in place of what the program's
    /// initialiser would have built here. The program is loaded and nothing
    /// has run.
    pub unsafe fn adopt(&mut self, c: &Carry) {
        let mut a = Adopt {
            c,
            made: vec![HOLE; c.records.len()],
        };
        // Keys first: text and symbols.
        for (i, r) in c.records.iter().enumerate() {
            if r.kind == CK::Text {
                a.made[i] = self.intern(&r.text);
            }
        }
        for (i, r) in c.records.iter().enumerate() {
            if r.kind == CK::Symbol {
                let description = r.words.first().map_or(UNDEF, |&w| match w {
                    Carried::Record(t) if c.records[t as usize].kind == CK::Text => {
                        a.made[t as usize]
                    }
                    _ => UNDEF,
                });
                a.made[i] = self.new_symbol(description);
            }
        }
        // The prototypes instructions name without a lookup are the
        // carried realm's own.
        for (which, &proto) in c.intrinsics.iter().enumerate() {
            let Carried::Record(p) = proto else {
                continue;
            };
            a.make(self, p as usize);
            let v = a.made[p as usize];
            *ptr(v) |= F_PROTO << 40;
            match which {
                0 => {
                    self.object_proto = v;
                    self.result_shape = u32::MAX;
                }
                1 => {
                    self.function_proto = v;
                    self.function_shape = u32::MAX;
                }
                2 => {
                    self.array_proto = v;
                    self.array_shape = self.root_shape(v, K_ARR, 0);
                }
                _ => self.string_proto = v,
            }
        }
        // The symbols instructions know by name.
        let known = c.globals.get(4).copied().unwrap_or(Carried::Undefined);
        if let Carried::Record(s) = property(c, known, b"iterator") {
            self.iterator_atom = self.atom_of(a.made[s as usize]);
        }
        if let Carried::Record(s) = property(c, known, b"hasInstance") {
            self.has_instance_atom = self.atom_of(a.made[s as usize]);
        }
        for i in 0..c.records.len() {
            a.make(self, i);
        }
        for i in 0..c.records.len() {
            a.fill(self, i);
        }
        for (i, &g) in c.globals.iter().enumerate() {
            if i < self.global_list.len() {
                *self.globals.add(i) = a.value(g);
            }
        }
    }
}
