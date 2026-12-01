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
    unsafe fn member(&mut self, group: u32, atom: u32) -> Run<Option<V>> {
        if let Some(&v) = self.members.get(&(group, atom)) {
            return Ok(v);
        }
        let key = self.atom_values[atom as usize];
        if atom == self.iterator_atom && (group == ARRAY || group == STRING) {
            // The floor steps arrays and strings natively; a program that
            // reads the method itself and calls it is refused there.
            let a = self.atom(b"@@iterator");
            let v = Some(self.native_perm(crate::native::N_UNSUPPORTED, a));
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
            return Ok(None);
        }
        let name = self.bytes(key).to_vec();
        let group_name = self.group_name(group);
        let mut full = group_name.clone();
        full.push(b'.');
        full.extend_from_slice(&name);
        let group_text = String::from_utf8_lossy(&group_name).into_owned();
        let id = crate::native::carried(&full);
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
        } else {
            None
        };
        self.members.insert((group, atom), found);
        Ok(found)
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
    /// The built-in a read of `atom` on `recv` reaches when no record on
    /// its chain has it.
    pub unsafe fn builtin_member(&mut self, recv: V, atom: u32) -> Run<Option<V>> {
        let mut groups: [(u32, V); 3] = [(u32::MAX, UNDEF); 3];
        let object = (OBJECT, self.object_proto);
        if is_obj(recv) {
            let p = ptr(recv);
            groups = match kind_of(p) {
                K_NATIVE => {
                    let name = *p.add(3);
                    let named = if is_str(name) {
                        self.atom_of(name) | NAMED
                    } else {
                        u32::MAX
                    };
                    [(named, UNDEF), (FUNCTION, self.function_proto), object]
                }
                K_FUN | K_BOUND => [(FUNCTION, self.function_proto), object, (u32::MAX, UNDEF)],
                K_ARR => [(ARRAY, self.array_proto), object, (u32::MAX, UNDEF)],
                K_GEN => [(GENERATOR, self.generator_proto), object, (u32::MAX, UNDEF)],
                _ => [object, (u32::MAX, UNDEF), (u32::MAX, UNDEF)],
            };
        } else if is_str(recv) && kind_of(ptr(recv)) == K_STR {
            groups = [(STRING, self.string_proto), object, (u32::MAX, UNDEF)];
        } else if is_num(recv) {
            groups = [(NUMBER, UNDEF), object, (u32::MAX, UNDEF)];
        } else if recv >> 48 == T_BOOL >> 48 {
            groups = [(BOOLEAN, UNDEF), object, (u32::MAX, UNDEF)];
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
            if let Some(v) = self.member(group, atom)? {
                if is_obj(holder) && self.own(holder, atom).is_none() {
                    self.make_room(64)?;
                    self.add(holder, atom, A_HIDDEN, v);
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
