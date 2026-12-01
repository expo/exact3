//! A realm's reachable heap as plain data, read at a turn boundary: what a
//! second interpreter of the same program needs to start from this realm's
//! state. It reads through the realm's own property methods; the built-in
//! prototypes it names are made if the program had not yet reached them,
//! as a first use would make them.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Carried {
    Undefined,
    Null,
    Hole,
    Bool(bool),
    Number(f64),
    /// An index into [`Carry::records`].
    Record(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarriedKind {
    Object,
    /// `words` are the elements, a hole where there is none.
    Array,
    /// `text` is the string.
    Text,
    /// `words[0]` is the description.
    Symbol,
    /// `function` is the body and `words` the captures.
    Function,
    /// `words` are the constructor, the parent, the prototype and the
    /// function that sets an instance's fields.
    Class,
    /// `words` are the keys and values in insertion order, alternating; a
    /// weak map is carried as a map.
    Map,
    /// `words` are the members in insertion order; a weak set is carried
    /// as a set.
    Set,
    /// `words` are the target, the receiver and the leading arguments.
    Bound,
    /// `words[0]` is the value.
    Cell,
    /// `words` are the getter and the setter.
    Accessor,
    /// A built-in function: `text` is its name.
    Builtin,
    /// A record of a kind not carried, with its properties alone.
    Other,
}

#[derive(Debug)]
pub struct CarriedRecord {
    pub kind: CarriedKind,
    pub proto: Carried,
    pub extensible: bool,
    pub callable: bool,
    pub function: u32,
    pub text: Vec<u8>,
    pub words: Vec<Carried>,
    /// Key, value or accessor, and the write, enumerate and configure bits.
    pub properties: Vec<(Carried, Carried, u8)>,
}

#[derive(Debug, Default)]
pub struct Carry {
    pub globals: Vec<Carried>,
    /// The prototypes of `Object`, `Function`, `Array` and `String`, in
    /// that order: what a literal or a primitive's method reaches without
    /// a lookup.
    pub intrinsics: Vec<Carried>,
    pub records: Vec<CarriedRecord>,
}

struct Walk {
    seen: HashMap<u64, u32>,
    queue: Vec<V>,
    out: Carry,
}

impl Walk {
    fn value(&mut self, v: V) -> Carried {
        if v == V::UNDEFINED {
            Carried::Undefined
        } else if v == V::NULL {
            Carried::Null
        } else if v == V::HOLE {
            Carried::Hole
        } else if let Some(b) = v.as_bool() {
            Carried::Bool(b)
        } else if v.reference().is_none() && v.core_id().is_none() {
            match v.as_number() {
                Some(n) => Carried::Number(n),
                None => Carried::Undefined,
            }
        } else {
            let next = self.seen.len() as u32;
            let at = *self.seen.entry(v.bits()).or_insert_with(|| {
                self.queue.push(v);
                next
            });
            Carried::Record(at)
        }
    }
}

impl Realm {
    /// The heap reachable from the globals.
    pub fn carry(&mut self) -> Carry {
        let mut walk = Walk {
            seen: HashMap::new(),
            queue: vec![],
            out: Carry::default(),
        };
        let globals = self.state.globals.clone();
        walk.out.globals = globals.iter().map(|&g| walk.value(g)).collect();
        for name in ["Object", "Function", "Array", "String"] {
            let family = exact_js_builtins_core::FAMILIES
                .iter()
                .find(|f| f.constructor == name);
            let proto = match (name, family) {
                ("Object", _) => self.standard_prototype().ok(),
                ("Function", _) => self.function_prototype().ok(),
                (_, Some(f)) => self.core_family(*f).ok().map(|(_, p)| p),
                _ => None,
            };
            let proto = walk.value(proto.unwrap_or(V::UNDEFINED));
            walk.out.intrinsics.push(proto);
        }
        let mut at = 0;
        while at < walk.queue.len() {
            let v = walk.queue[at];
            at += 1;
            let record = self.carried(v, &mut walk);
            walk.out.records.push(record);
        }
        walk.out
    }

    fn carried(&mut self, v: V, walk: &mut Walk) -> CarriedRecord {
        let mut record = CarriedRecord {
            kind: CarriedKind::Other,
            proto: Carried::Null,
            extensible: true,
            callable: false,
            function: 0,
            text: vec![],
            words: vec![],
            properties: vec![],
        };
        let Some((kind, _)) = v.reference() else {
            // A built-in named by an immediate.
            record.kind = CarriedKind::Builtin;
            record.callable = true;
            if let Some((group, name)) = v.native() {
                record.text = format!("{group}.{name}").into_bytes();
            }
            let proto = self.function_prototype().unwrap_or(V::NULL);
            record.proto = walk.value(proto);
            return record;
        };
        let words = |r: &Self| -> Vec<V> {
            r.state
                .heap
                .words(v)
                .map(|w| w.collect())
                .unwrap_or_default()
        };
        match kind {
            K::String => {
                record.kind = CarriedKind::Text;
                record.text = self
                    .state
                    .heap
                    .bytes(v)
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
                return record;
            }
            K::Symbol => {
                record.kind = CarriedKind::Symbol;
                record.words = words(self).iter().take(1).map(|&w| walk.value(w)).collect();
                return record;
            }
            K::Cell => {
                record.kind = CarriedKind::Cell;
                record.words = words(self).iter().take(1).map(|&w| walk.value(w)).collect();
                return record;
            }
            K::Getter => {
                record.kind = CarriedKind::Accessor;
                record.words = words(self).iter().take(2).map(|&w| walk.value(w)).collect();
                return record;
            }
            K::BigInt | K::Slots | K::Suspended | K::IteratorRecord | K::Enumeration => {
                return record;
            }
            K::Closure => {
                record.kind = CarriedKind::Function;
                record.function = self.function(v).unwrap_or(0);
                let captures = self
                    .program()
                    .map(|p| p.functions[record.function as usize].captures as usize)
                    .unwrap_or(0);
                record.words = words(self)
                    .iter()
                    .skip(1)
                    .take(captures)
                    .map(|&w| walk.value(w))
                    .collect();
            }
            K::Class => {
                record.kind = CarriedKind::Class;
                record.words = words(self).iter().take(4).map(|&w| walk.value(w)).collect();
            }
            K::WeakMap | K::WeakSet => {
                // A weak collection's rows are the realm's, by owner.
                record.kind = if kind == K::WeakMap {
                    CarriedKind::Map
                } else {
                    CarriedKind::Set
                };
                let rows: Vec<(V, V)> = self
                    .state
                    .weak
                    .iter()
                    .filter(|r| r.owner == v)
                    .map(|r| (r.key, r.value))
                    .collect();
                for (key, value) in rows {
                    record.words.push(walk.value(key));
                    if kind == K::WeakMap {
                        record.words.push(walk.value(value));
                    }
                }
            }
            K::Map | K::Set => {
                record.kind = if kind == K::Map {
                    CarriedKind::Map
                } else {
                    CarriedKind::Set
                };
                let mut at = 0;
                while let Ok((Some(key), next)) = self.next_row(v, at, 0) {
                    record.words.push(walk.value(key));
                    if kind == K::Map {
                        let value = self.next_row(v, at, 1).ok().and_then(|r| r.0);
                        record.words.push(walk.value(value.unwrap_or(V::UNDEFINED)));
                    }
                    at = next;
                }
            }
            K::BoundFn => {
                record.kind = CarriedKind::Bound;
                let all = words(self);
                record.words = all
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != 2)
                    .map(|(_, &w)| walk.value(w))
                    .collect();
            }
            K::Array => {
                record.kind = CarriedKind::Array;
                let n = self.array_length(v).unwrap_or(0);
                for i in 0..n {
                    let e = self.element(v, i).ok().flatten().unwrap_or(V::HOLE);
                    record.words.push(walk.value(e));
                }
            }
            K::Object | K::Instance => record.kind = CarriedKind::Object,
            _ => {}
        }
        record.callable = self.is_callable(v);
        if kind == K::BuiltinFn || kind == K::NativeFn {
            record.kind = CarriedKind::Builtin;
            let identity = words(self).first().copied().unwrap_or(V::UNDEFINED);
            if let Some((group, name)) = identity.native() {
                record.text = format!("{group}.{name}").into_bytes();
            }
        }
        record.extensible = self.extensible(v).unwrap_or(true);
        let proto = self.resolved_proto(v).unwrap_or(V::NULL);
        record.proto = walk.value(proto);
        if kind == K::Array {
            // An array's elements are carried above; its named properties
            // are in its own object, when it has one.
            let own = self.own_object(v).unwrap_or(v);
            if own != v {
                self.carried_properties(own, &mut record, walk);
            }
        } else {
            self.carried_properties(v, &mut record, walk);
        }
        // Private fields are carried as properties under their names.
        let bag = v
            .reference()
            .and_then(|(_, id)| self.state.private.get(&id).copied());
        if let Some(bag) = bag {
            self.carried_properties(bag, &mut record, walk);
        }
        record
    }

    fn carried_properties(&mut self, v: V, record: &mut CarriedRecord, walk: &mut Walk) {
        let keys = self.property_keys(v, true, false).unwrap_or_default();
        for key in keys {
            if let Ok(Some(p)) = self.own_descriptor(v, key) {
                let k = walk.value(key);
                let value = walk.value(p.value);
                record.properties.push((k, value, p.flags));
            }
        }
    }
}

impl Realm {
    /// Set the two limits at a turn boundary for an interpreter comparison.
    pub fn measure_call_limits(&mut self, limits: Limits) {
        self.state.limits.call_fuel = limits.call_fuel;
        self.state.limits.heap_bytes = limits.heap_bytes;
    }
}
