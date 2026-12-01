//! Built-in members found where a read misses: the floor's own built-ins
//! by `group.name`, `Math` through the shared pure functions and constants
//! of the core built-ins crate, and, for a member `js/vm` has that the
//! floor lacks, a refusal that names it. A method found for a prototype is
//! kept on it, so the read site caches it as any inherited method; a
//! namespace's member is kept in a table, as the namespace is permanent.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

const OBJECT: u32 = 0;
const FUNCTION: u32 = 1;
const ARRAY: u32 = 2;
const STRING: u32 = 3;
const NUMBER: u32 = 4;
const BOOLEAN: u32 = 5;
const GENERATOR: u32 = 6;
/// A namespace or constructor: the group is its own name's atom.
const NAMED: u32 = 1 << 31;

impl Vm {
    fn group_name(&self, group: u32) -> Vec<u8> {
        match group {
            OBJECT => b"object".to_vec(),
            FUNCTION => b"function".to_vec(),
            ARRAY => b"array".to_vec(),
            STRING => b"string".to_vec(),
            NUMBER => b"number".to_vec(),
            BOOLEAN => b"boolean".to_vec(),
            GENERATOR => b"generator".to_vec(),
            // SAFETY: a named group's atom is a string the realm interned.
            _ => unsafe {
                self.bytes(self.atom_values[(group & !NAMED) as usize])
                    .to_vec()
            },
        }
    }
    /// The member `atom` of built-in `group`, made once.
    unsafe fn member(&mut self, group: u32, atom: u32, lacking: bool) -> Run<Option<V>> {
        if group & NAMED != 0 && atom == self.prototype_atom {
            // A constructor's prototype is the realm's own record for it.
            let proto = match self.group_name(group).as_slice() {
                b"Object" => self.object_proto,
                b"Array" => self.array_proto,
                b"Function" => self.function_proto,
                b"String" => self.string_proto,
                n @ (b"Map" | b"Set" | b"WeakMap" | b"WeakSet" | b"Promise" | b"RegExp"
                | b"Date" | b"DataView" | b"Iterator") => self.collection_proto(n),
                n @ (b"Number" | b"Boolean" | b"BigInt" | b"Symbol") => {
                    let p = self.collection_proto(n);
                    let i = [&b"Number"[..], b"Boolean", b"BigInt", b"Symbol"]
                        .iter()
                        .position(|m| *m == n)
                        .unwrap();
                    self.prim_protos[i] = p;
                    p
                }
                n if n == b"ArrayBuffer"
                    || n == b"TypedArray"
                    || crate::typed::type_of(n).is_some() =>
                {
                    self.collection_proto(n)
                }
                n if crate::objects::ERRORS.contains(&String::from_utf8_lossy(n).as_ref()) => {
                    self.error_proto(n)
                }
                _ => UNDEF,
            };
            if proto != UNDEF {
                return Ok(Some(proto));
            }
        }
        if let Some(&v) = self.members.get(&(group, atom)) {
            return Ok(v);
        }
        let key = self.atom_values[atom as usize];
        if atom == self.iterator_atom && (group == ARRAY || group == STRING) {
            // An array's own iterator is its values; a string's is refused
            // where it is called.
            let name: &[u8] = if group == ARRAY {
                b"array.values"
            } else {
                b"string.@@iterator"
            };
            let a = self.atom(name);
            let v = Some(self.native_perm(crate::native::carried(name), a));
            self.members.insert((group, atom), v);
            return Ok(v);
        }
        if atom == self.iterator_atom && group & NAMED != 0 {
            let name: &[u8] = match self.group_name(group).as_slice() {
                b"map" => b"map.entries",
                b"set" => b"set.values",
                b"typed-array" => b"typed-array.values",
                _ => b"",
            };
            if !name.is_empty() {
                let a = self.atom(name);
                let v = Some(self.native_perm(crate::native::carried(name), a));
                self.members.insert((group, atom), v);
                return Ok(v);
            }
        }
        if atom == self.constructor_atom {
            // A class prototype's constructor is the class.
            let class: &[u8] = match self.group_name(group).as_slice() {
                b"object" => b"Object",
                b"function" => b"Function",
                b"array" => b"Array",
                b"string" => b"String",
                b"number" => b"Number",
                b"boolean" => b"Boolean",
                b"bigint" => b"BigInt",
                b"map" => b"Map",
                b"set" => b"Set",
                b"weakMap" => b"WeakMap",
                b"weakSet" => b"WeakSet",
                b"promise" => b"Promise",
                b"date" => b"Date",
                b"regexp" => b"RegExp",
                b"arrayBuffer" => b"ArrayBuffer",
                b"dataView" => b"DataView",
                b"typed-array" => b"TypedArray",
                _ => b"",
            };
            if !class.is_empty() {
                let v = Some(self.core_global(class));
                self.members.insert((group, atom), v);
                return Ok(v);
            }
        }
        if group & NAMED != 0 && self.group_name(group) == b"asyncGenerator" {
            // An async generator is its own async iterator.
            let symbol = self.well_known(b"asyncIterator").unwrap();
            if self.atom_of(symbol) == atom {
                let id = crate::native::carried(b"global.\0iteratorIdentity");
                let a = self.atom(b"global.\0iteratorIdentity");
                let v = Some(self.native_perm(id, a));
                self.members.insert((group, atom), v);
                return Ok(v);
            }
        }
        if atom == self.iterator_atom && group & NAMED != 0 && self.group_name(group) == b"iterator"
        {
            // %IteratorPrototype%[Symbol.iterator] answers its receiver.
            let id = crate::native::carried(b"global.\0iteratorIdentity");
            let a = self.atom(b"global.\0iteratorIdentity");
            let v = Some(self.native_perm(id, a));
            self.members.insert((group, atom), v);
            return Ok(v);
        }
        if atom == self.iterator_atom && group == GENERATOR {
            // A generator is its own iterator.
            let id = crate::native::carried(b"global.\0iteratorIdentity");
            let a = self.atom(b"global.\0iteratorIdentity");
            let v = Some(self.native_perm(id, a));
            self.members.insert((group, atom), v);
            return Ok(v);
        }
        if !(is_str(key) && kind_of(ptr(key)) == K_STR) {
            return self.symbol_member(group, atom);
        }
        let name = self.bytes(key).to_vec();
        if name.starts_with(b"\0Symbol.") {
            // A well-known symbol's atom is its hidden name.
            return self.symbol_member(group, atom);
        }
        let group_name = self.group_name(group);
        let mut full = group_name.clone();
        full.push(b'.');
        full.extend_from_slice(&name);
        let group_text = String::from_utf8_lossy(&group_name).into_owned();
        let mut id = crate::native::carried(&full);
        if id == crate::native::N_UNSUPPORTED && group == GENERATOR {
            // A generator inherits %IteratorPrototype%'s methods.
            let mut above = b"iterator.".to_vec();
            above.extend_from_slice(&name);
            id = crate::native::carried(&above);
        }
        let known = if group_text == "Symbol" {
            self.well_known(&name)
        } else {
            None
        };
        let found = if known.is_some() {
            known
        } else if id != crate::native::N_UNSUPPORTED {
            let a = self.atom(&full);
            Some(self.native_perm(id, a))
        } else if let (Some(kind), b"BYTES_PER_ELEMENT") =
            (crate::typed::type_of(&group_name), name.as_slice())
        {
            Some(int(crate::typed::width(kind) as i32))
        } else if let Some(c) = exact_js_builtins_core::constant(&group_text, &name) {
            Some(num(c))
        } else if group_text == "Math" && exact_js_builtins_core::resolve("Math", &name).is_some() {
            let a = self.atom(&full);
            Some(self.native_perm(crate::native::N_MATH, a))
        } else if exact_js_builtins_core::resolve(&group_text, &name).is_some() {
            let text = format!(
                "the built-in {} is left out",
                String::from_utf8_lossy(&full)
            );
            return Err(self.leaves_out(&text));
        } else if self.vm_has(&group_text, &name) {
            let text = format!(
                "the built-in {} is left out",
                String::from_utf8_lossy(&full)
            );
            return Err(self.leaves_out(&text));
        } else if lacking {
            // A member of a global the floor has none of.
            let text = format!(
                "the built-in {} is left out",
                String::from_utf8_lossy(&full)
            );
            return Err(self.leaves_out(&text));
        } else {
            None
        };
        self.members.insert((group, atom), found);
        Ok(found)
    }
    /// A well-known symbol's member of `group`: `js/vm`'s text where its
    /// value is text (a `Symbol.toStringTag`), a refusal for any other it
    /// has, and absent otherwise.
    unsafe fn symbol_member(&mut self, group: u32, atom: u32) -> Run<Option<V>> {
        const NAMES: &[&[u8]] = &[
            b"asyncIterator",
            b"hasInstance",
            b"toPrimitive",
            b"toStringTag",
            b"species",
            b"isConcatSpreadable",
            b"unscopables",
            b"match",
            b"matchAll",
            b"replace",
            b"search",
            b"split",
            b"iterator",
        ];
        let Some(name) = NAMES.iter().find(|n| {
            let mut key = b"\0Symbol.".to_vec();
            key.extend_from_slice(n);
            self.atom(&key) == atom
        }) else {
            return Ok(None);
        };
        let group_text = String::from_utf8_lossy(&self.group_name(group)).into_owned();
        let mut member = b"@@".to_vec();
        member.extend_from_slice(name);
        let mut prefix = group_text.as_bytes().to_vec();
        prefix.push(b'.');
        prefix.extend_from_slice(&member);
        prefix.push(b'=');
        let names = self
            .vm_names
            .get_or_insert_with(crate::census::vm_member_names);
        let text = names
            .iter()
            .find(|k| k.starts_with(&prefix))
            .map(|k| k[prefix.len()..].to_vec());
        let found = if let Some(text) = text {
            Some(self.intern(&text))
        } else if self.vm_has(&group_text, &member) {
            let what = format!(
                "the built-in {group_text}[Symbol.{}] is left out",
                String::from_utf8_lossy(name)
            );
            return Err(self.leaves_out(&what));
        } else {
            None
        };
        self.members.insert((group, atom), found);
        Ok(found)
    }
    /// Whether `js/vm` has this member of the group, or, for a generator,
    /// of the iterator prototype above it.
    fn vm_has(&mut self, group: &str, name: &[u8]) -> bool {
        let names = self
            .vm_names
            .get_or_insert_with(crate::census::vm_member_names);
        let has = |g: &str| {
            let mut k = g.as_bytes().to_vec();
            k.push(b'.');
            k.extend_from_slice(name);
            names.contains(&k)
        };
        has(group)
            || (group == "generator" && has("iterator"))
            || (crate::typed::type_of(group.as_bytes()).is_some() && has("TypedArray"))
    }
    /// Whether `holder` is on the chain a read of `recv` walks.
    unsafe fn on_chain(&self, recv: V, holder: V) -> bool {
        let mut o = if is_obj(recv) {
            recv
        } else {
            self.proto_of(recv)
        };
        while is_obj(o) {
            if o == holder {
                return true;
            }
            o = self.shapes[*ptr(o) as u32 as usize].proto;
        }
        false
    }
    /// The realm's prototypes below `Object.prototype` that hold their
    /// group's members, each with its group.
    unsafe fn realm_prototypes(&mut self) -> Vec<(V, u32)> {
        let mut list = vec![
            (self.array_proto, ARRAY),
            (self.string_proto, STRING),
            (self.function_proto, FUNCTION),
            (self.generator_proto, GENERATOR),
        ];
        for i in 0..self.error_protos.len() {
            let o = self.error_protos[i].1;
            if is_obj(o) && *ptr(o) & (F_REALM << 40) != 0 {
                if let Some(g) = self.realm_group(o, false) {
                    list.push((o, self.atom(g) | NAMED));
                }
            }
        }
        list
    }
    /// Makes `atom` on `o` where `group` has it and `o` has not: a member
    /// the floor would refuse is not made, and its refusal is dropped.
    unsafe fn keep_member(&mut self, o: V, group: u32, atom: u32) -> Run<()> {
        if !is_obj(o) || self.own(o, atom).is_some() || self.deleted(o, atom) {
            return Ok(());
        }
        let at = self.scratch.len();
        self.scratch.push(o);
        let (status, left_out) = (self.status, std::mem::take(&mut self.left_out));
        let found = self.member(group, atom, false);
        if found.is_err() && self.status == Status::LeftOut {
            self.status = status;
        }
        self.left_out = left_out;
        let v = match found {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.scratch.truncate(at);
                return Ok(());
            }
            Err(e) if self.status != Status::Running => {
                self.scratch.truncate(at);
                return Err(e);
            }
            Err(_) => {
                self.scratch.truncate(at);
                return Ok(());
            }
        };
        self.scratch.push(v);
        let room = self.make_room(64);
        let (o, v) = (self.scratch[at], self.scratch[at + 1]);
        self.scratch.truncate(at);
        room?;
        if self.own(o, atom).is_none() {
            self.add(o, atom, A_HIDDEN, v);
        }
        Ok(())
    }
    /// Before `Object.prototype` keeps its member `atom`, each realm
    /// prototype whose group has a member of that name keeps its own.
    unsafe fn make_shadowing(&mut self, atom: u32) -> Run<()> {
        let n = self.realm_prototypes().len();
        for i in 0..n {
            // Each step may collect: the list is read again by place.
            let (o, group) = self.realm_prototypes()[i];
            self.keep_member(o, group, atom)?;
        }
        Ok(())
    }
    /// A realm prototype made after `Object.prototype` kept some members
    /// keeps its own of those names.
    pub unsafe fn complete_prototype(&mut self, o: V) -> Run<()> {
        let Some(g) = self.realm_group(o, false) else {
            return Ok(());
        };
        let group = self.atom(g) | NAMED;
        let shape = *ptr(self.object_proto) as u32;
        let kept: Vec<u32> = self.keys(shape).into_iter().map(|(k, _)| k).collect();
        let at = self.scratch.len();
        self.scratch.push(o);
        for atom in kept {
            if let Err(e) = self.keep_member(self.scratch[at], group, atom) {
                self.scratch.truncate(at);
                return Err(e);
            }
        }
        self.scratch.truncate(at);
        Ok(())
    }
    /// Whether `v` is the built-in constructor `name`: the realm's own, or
    /// the record a carried heap made for it.
    pub unsafe fn is_builtin_named(&mut self, v: V, name: &[u8]) -> bool {
        // The record's own name first: finding the global by name scans
        // the natives' table.
        if is_kind(v, K_NATIVE) && is_str(*ptr(v).add(3)) {
            let own = self.bytes(*ptr(v).add(3));
            if own == name || own.strip_prefix(b"global.") == Some(name) {
                return true;
            }
        }
        v == self.core_global(name)
    }
    /// The hidden key that marks `atom` deleted from a built-in record.
    fn gone(&mut self, atom: u32) -> u32 {
        self.atom(format!("\0gone.{atom}").as_bytes())
    }
    /// Whether the program deleted the built-in member `atom` of `o`.
    pub unsafe fn deleted(&mut self, o: V, atom: u32) -> bool {
        let gone = self.gone(atom);
        self.own(o, gone).is_some()
    }
    /// Marks a built-in record's member deleted, so it is not made again.
    pub unsafe fn mark_deleted(&mut self, o: V, atom: u32) -> Run<()> {
        if !self.is_builtin_record(o) || self.deleted(o, atom) {
            return Ok(());
        }
        let gone = self.gone(atom);
        self.scratch.push(o);
        let room = self.make_room(16);
        let o = self.scratch.pop().unwrap();
        room?;
        self.add(o, gone, A_HIDDEN, TRUE);
        Ok(())
    }
    pub unsafe fn is_builtin_record(&self, o: V) -> bool {
        is_obj(o)
            && (kind_of(ptr(o)) == K_NATIVE
                || *ptr(o) & (F_REALM << 40) != 0
                || [
                    self.array_proto,
                    self.string_proto,
                    self.function_proto,
                    self.generator_proto,
                    self.object_proto,
                ]
                .contains(&o))
    }
    /// Whether a built-in record (a realm prototype, a built-in function
    /// or namespace) has `atom` as an own member the floor makes when it is
    /// first read: the member is made, and kept, here.
    pub unsafe fn lazy_own(&mut self, o: V, atom: u32) -> Run<bool> {
        if !self.is_builtin_record(o) || self.deleted(o, atom) {
            return Ok(false);
        }
        self.scratch.push(o);
        let found = self.builtin_member(o, atom);
        let o = self.scratch.pop().unwrap();
        Ok(found?.is_some() && self.own(o, atom).is_some())
    }
    /// The built-in a read of `atom` on `recv` reaches when no record on
    /// its chain has it.
    pub unsafe fn builtin_member(&mut self, recv: V, atom: u32) -> Run<Option<V>> {
        // The compiler keeps the global object in global slot 2.
        if is_obj(recv) && recv == *self.globals.add(2) {
            let key = self.atom_values[atom as usize];
            if is_str(key) && kind_of(ptr(key)) == K_STR {
                let name = String::from_utf8_lossy(self.bytes(key)).into_owned();
                if matches!(name.as_str(), "Reflect" | "Date" | "Proxy" | "BigInt")
                    || crate::typed::type_of(name.as_bytes()).is_some()
                {
                    return Ok(Some(self.core_global(name.as_bytes())));
                }
                if vm_global(&name) {
                    return Err(self.leaves_out(&format!("the global {name} is left out")));
                }
            }
            // Otherwise the global object reads `Object.prototype`'s
            // members as any record does.
        }
        if is_kind(recv, K_OBJ) && *ptr(recv) & (F_NAMESPACE << 40) != 0 {
            let ns = self.atom(b"\0namespace");
            if let Some((slot, _, _)) = self.own(recv, ns) {
                // A module namespace: the export's live global.
                let pairs = ptr(*slot);
                let n = *pairs.add(1) as usize;
                for i in (0..n).step_by(2) {
                    let name = *pairs.add(2 + i);
                    if is_str(name) && self.atom_of(name) == atom {
                        let global = to_f64(*pairs.add(3 + i)) as usize;
                        return Ok(Some(*self.globals.add(global)));
                    }
                }
                return Ok(None);
            }
        }
        // An index is no built-in's member: a record's missing elements
        // are answered here, before any group is looked for.
        let key = self.atom_values[atom as usize];
        if is_str(key) && kind_of(ptr(key)) == K_STR {
            let text = self.bytes(key);
            if !text.is_empty() && text.len() < 10 && text.iter().all(u8::is_ascii_digit) {
                return Ok(None);
            }
        }
        let mut groups: [(u32, V); 3] = [(u32::MAX, UNDEF); 3];
        let mut lacking = false;
        let object = (OBJECT, self.object_proto);
        if is_kind(recv, K_OBJ) && *ptr(recv) & (crate::typed::F_TYPED << 40) != 0 {
            if let Some(v) = crate::typed::typed_member(self, recv, atom)? {
                return Ok(Some(v));
            }
        }
        let group = if is_obj(recv) && matches!(kind_of(ptr(recv)), K_OBJ | K_MAP | K_GEN) {
            self.collection_group(recv)
        } else {
            None
        };
        if group == Some(b"regexp") && self.is_regexp(recv) {
            if let Some(v) = crate::regexps::regexp_member(self, recv, atom)? {
                return Ok(Some(v));
            }
        }
        // A prototype read as itself answers its own group's methods.
        let own_group = [
            (self.array_proto, ARRAY),
            (self.string_proto, STRING),
            (self.function_proto, FUNCTION),
            (self.generator_proto, GENERATOR),
        ]
        .into_iter()
        .find(|&(p, _)| p == recv);
        let realm_own =
            if own_group.is_none() && is_kind(recv, K_OBJ) && *ptr(recv) & (F_REALM << 40) != 0 {
                self.realm_group(recv, false)
            } else {
                None
            };
        if own_group.is_none() && realm_own.is_none() && group.is_none() && is_kind(recv, K_OBJ) {
            // A record under one of the realm's own prototypes (a string's
            // wrapper, a record made from `Array.prototype`) reads that
            // prototype's methods as the prototype itself does.
            let mut o = self.proto_of(recv);
            while is_obj(o) {
                if o == self.array_proto
                    || o == self.string_proto
                    || o == self.function_proto
                    || o == self.generator_proto
                    || (*ptr(o) & (F_REALM << 40) != 0
                        && self.realm_group(o, false) == Some(&b"iterator"[..]))
                {
                    return self.builtin_member(o, atom);
                }
                o = self.proto_of(o);
            }
        }
        if is_obj(recv) && matches!(kind_of(ptr(recv)), K_FUN | K_BOUND) {
            // A class under a built-in constructor inherits its statics,
            // most of which construct their receiver: refused, not absent.
            let mut o = self.proto_of(recv);
            while is_obj(o) && o != self.function_proto {
                if is_kind(o, K_NATIVE) && is_str(*ptr(o).add(3)) {
                    let named = self.atom_of(*ptr(o).add(3)) | NAMED;
                    if self.member(named, atom, true)?.is_some() {
                        return Err(self.leaves_out(
                            "a built-in's static read through a subclass is left out",
                        ));
                    }
                    break;
                }
                o = self.proto_of(o);
            }
        }
        if let Some((holder, group)) = own_group {
            groups = [(group, holder), object, (u32::MAX, UNDEF)];
        } else if let Some(g) = realm_own {
            // A class prototype read as itself holds its class's methods.
            let named = self.atom(g) | NAMED;
            groups = [(named, recv), object, (u32::MAX, UNDEF)];
        } else if is_obj(recv) {
            let p = ptr(recv);
            groups = match kind_of(p) {
                K_NATIVE => {
                    lacking = as_int(*p.add(2)) as usize == crate::native::N_UNSUPPORTED;
                    let name = *p.add(3);
                    let named = if is_str(name) {
                        self.atom_of(name) | NAMED
                    } else {
                        u32::MAX
                    };
                    // A built-in keeps the members read of it as its own; a
                    // namespace (`Math`, `JSON`, `Reflect`) is no function.
                    let namespace = is_str(name)
                        && matches!(
                            self.bytes(name),
                            b"Math" | b"JSON" | b"Reflect" | b"Atomics"
                        );
                    if namespace {
                        // Its members are the core's; one it lacks is absent.
                        lacking = false;
                        [(named, recv), object, (u32::MAX, UNDEF)]
                    } else {
                        [(named, recv), (FUNCTION, self.function_proto), object]
                    }
                }
                K_FUN | K_BOUND => [(FUNCTION, self.function_proto), object, (u32::MAX, UNDEF)],
                K_ARR => [(ARRAY, self.array_proto), object, (u32::MAX, UNDEF)],
                K_GEN => match group {
                    Some(group) => {
                        let named = self.atom(group) | NAMED;
                        [(named, UNDEF), object, (u32::MAX, UNDEF)]
                    }
                    None => [(GENERATOR, self.generator_proto), object, (u32::MAX, UNDEF)],
                },
                K_MAP => match group {
                    Some(group) => {
                        // A collection's methods are kept on its class's
                        // prototype, where its read sites cache them.
                        let named = self.atom(group) | NAMED;
                        let class: &[u8] = match group {
                            b"map" => b"Map",
                            b"set" => b"Set",
                            b"weakMap" => b"WeakMap",
                            b"weakSet" => b"WeakSet",
                            _ => b"",
                        };
                        let holder = if class.is_empty() {
                            UNDEF
                        } else {
                            self.collection_proto(class)
                        };
                        let holder = if is_obj(holder) && self.on_chain(recv, holder) {
                            holder
                        } else {
                            UNDEF
                        };
                        [(named, holder), object, (u32::MAX, UNDEF)]
                    }
                    None => [object, (u32::MAX, UNDEF), (u32::MAX, UNDEF)],
                },
                _ => match group {
                    Some(group) => {
                        let named = self.atom(group) | NAMED;
                        [(named, UNDEF), object, (u32::MAX, UNDEF)]
                    }
                    None => [object, (u32::MAX, UNDEF), (u32::MAX, UNDEF)],
                },
            };
        } else if crate::bigints::is_big(recv) {
            let named = self.atom(b"bigint") | NAMED;
            groups = [(named, UNDEF), object, (u32::MAX, UNDEF)];
        } else if is_str(recv) && kind_of(ptr(recv)) == K_STR {
            groups = [(STRING, self.string_proto), object, (u32::MAX, UNDEF)];
        } else if is_num(recv) {
            groups = [(NUMBER, UNDEF), object, (u32::MAX, UNDEF)];
        } else if recv >> 48 == T_BOOL >> 48 {
            groups = [(BOOLEAN, UNDEF), object, (u32::MAX, UNDEF)];
        } else if is_str(recv) {
            // A symbol reads `Symbol.prototype`'s members.
            let named = self.atom(b"symbol") | NAMED;
            groups = [(named, UNDEF), object, (u32::MAX, UNDEF)];
        }
        for (group, holder) in groups {
            if group == u32::MAX {
                continue;
            }
            // A prototype group answers only where its prototype is on the
            // chain: a record made with no prototype has no methods.
            if is_obj(holder) && !self.on_chain(recv, holder) {
                continue;
            }
            if group == FUNCTION && (atom == self.name_atom || atom == self.length_atom) {
                // A function's own name and length.
                let p = ptr(recv);
                return Ok(match kind_of(p) {
                    K_FUN if atom == self.name_atom => {
                        let n = *p.add(FUN_NAME);
                        Some(if is_str(n) { n } else { self.intern(b"") })
                    }
                    K_FUN => Some(int(as_int(*p.add(FUN_INFO)) >> 1)),
                    K_NATIVE if atom == self.name_atom => {
                        let full = self.bytes(*p.add(3)).to_vec();
                        let last = full.rsplit(|&c| c == b'.').next().unwrap_or(&[]).to_vec();
                        Some(self.intern(&last))
                    }
                    _ => return Err(self.leaves_out("the length of a built-in is left out")),
                });
            }
            if let Some(v) = self.member(group, atom, lacking && group & NAMED != 0)? {
                if is_obj(holder) && self.deleted(holder, atom) {
                    // The program deleted this member of the built-in.
                    continue;
                }
                if is_obj(holder) && self.own(holder, atom).is_none() {
                    // Room first: a collection moves the holder and the value.
                    let at = self.scratch.len();
                    self.scratch.extend_from_slice(&[holder, v]);
                    if group == OBJECT {
                        // `Object.prototype`'s member, once made, would
                        // hide the members of that name below it.
                        let shadowed = self.make_shadowing(atom);
                        if let Err(e) = shadowed {
                            self.scratch.truncate(at);
                            return Err(e);
                        }
                    }
                    let room = self.make_room(64);
                    let (holder, v) = (self.scratch[at], self.scratch[at + 1]);
                    self.scratch.truncate(at);
                    room?;
                    // A constructor's prototype and a numeric constant
                    // (`Math.PI`, `Number.EPSILON`) are fixed.
                    let attrs = if (group & NAMED != 0 && atom == self.prototype_atom) || is_num(v)
                    {
                        A_HIDDEN | A_READONLY | A_FIXED
                    } else {
                        A_HIDDEN
                    };
                    self.add(holder, atom, attrs, v);
                    return Ok(Some(v));
                }
                return Ok(Some(v));
            }
        }
        Ok(None)
    }
}

/// A `Math` function, through the core built-ins' own arithmetic.
pub unsafe fn math(vm: &mut Vm, name: V, args: *mut V, argc: usize) -> Run<V> {
    let full = vm.bytes(name).to_vec();
    if full == b"Math.random" {
        let v = exact_js_builtins_core::random(&vm.random_seed, vm.random_position);
        vm.random_position += 1;
        return Ok(num(v));
    }
    let op = full
        .strip_prefix(b"Math.")
        .and_then(|n| exact_js_builtins_core::resolve("Math", n))
        .and_then(exact_js_builtins_core::identity);
    let Some((_, op)) = op else {
        return Err(vm.leaves_out("a Math function the core does not name"));
    };
    let mut xs = Vec::with_capacity(argc);
    for i in 0..argc {
        xs.push(vm.to_number(*args.add(i))?);
    }
    match exact_js_builtins_core::math(op, &xs) {
        Some(f) => Ok(num(f)),
        None => {
            let text = format!(
                "the built-in {} is left out",
                String::from_utf8_lossy(&full)
            );
            Err(vm.leaves_out(&text))
        }
    }
}

/// Whether `js/vm`'s realm has a global of this name, with every unit.
fn vm_global(name: &str) -> bool {
    const OTHERS: &[&str] = &[
        "Math",
        "JSON",
        "Reflect",
        "Proxy",
        "Intl",
        "Atomics",
        "RegExp",
        "Function",
        "Error",
        "TypeError",
        "RangeError",
        "SyntaxError",
        "ReferenceError",
        "EvalError",
        "URIError",
        "AggregateError",
        "ArrayBuffer",
        "SharedArrayBuffer",
        "DataView",
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "Int16Array",
        "Uint16Array",
        "Int32Array",
        "Uint32Array",
        "Float16Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
        "WeakRef",
        "FinalizationRegistry",
        "globalThis",
        "structuredClone",
        "queueMicrotask",
        "console",
        "TextEncoder",
        "TextDecoder",
        "URL",
        "URLSearchParams",
        "setTimeout",
        "clearTimeout",
        "fetch",
        "Headers",
        "Request",
        "Response",
        "AbortController",
        "AbortSignal",
        "crypto",
        "DisposableStack",
        "AsyncDisposableStack",
        "SuppressedError",
        "escape",
        "unescape",
    ];
    exact_js_builtins_core::FAMILIES
        .iter()
        .any(|f| f.constructor == name)
        || exact_js_builtins_core::resolve("global", name.as_bytes()).is_some()
        || OTHERS.contains(&name)
}
