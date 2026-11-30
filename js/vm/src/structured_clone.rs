//! The seam of the structured clone unit (LLP 1189 §6.1). The unit owns the
//! walk: its order, what it keeps and refuses, and its prices. The VM owns
//! the object model the walk reads and builds, the roots and the charge.
use super::*;
use exact_js_builtins_core::Operation as Op;
use heap::{type_error, Location, Payload};
use seam::Key;
use shape::{ShapeKey, DICTIONARY};

/// What HTML's serialization makes of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneKind {
    /// Undefined, null, a boolean, a number, a string or a BigInt.
    Primitive,
    Boxed,
    Date,
    RegExp,
    Buffer,
    View,
    Map,
    Set,
    Error,
    Array,
    Plain,
    /// A value serialization refuses, named for the error's message.
    Refused(&'static str),
}

/// An array buffer as serialization reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloneBuffer {
    pub shared: bool,
    pub detached: bool,
    pub bytes: usize,
}

/// What marks an ordinary object or instance, as serialization tells such
/// objects apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneMark {
    /// No internal slot: its own properties, and private fields at most.
    Plain,
    /// A view of a host record, which a write makes an ordinary object.
    HostRecord,
    Error,
    RegExp,
    Arguments,
    Intl,
    RegExpStringIterator,
    /// What `Iterator.from` wraps an iterator that is no `Iterator` in.
    WrappedIterator,
    /// An iterator helper, and what `Iterator.concat` and the zips answer.
    IteratorHelper,
    /// An internal slot `SLOTS` does not list, or the slots of two marks.
    Unlisted,
}

impl CloneMark {
    /// Every mark, in the enumeration's order. `Unlisted` is the last, so
    /// the list has no room to leave out a mark added before it.
    pub const ALL: [Self; Self::Unlisted as usize + 1] = [
        Self::Plain,
        Self::HostRecord,
        Self::Error,
        Self::RegExp,
        Self::Arguments,
        Self::Intl,
        Self::RegExpStringIterator,
        Self::WrappedIterator,
        Self::IteratorHelper,
        Self::Unlisted,
    ];
}

/// Every internal slot the VM keeps in a private bag, with the mark it
/// gives. A bag's string key is such a slot, since a private field's key is
/// a symbol; one this table does not list marks its object `Unlisted`, as
/// HTML refuses an object with an internal slot it does not name.
const SLOTS: &[(&[u8], CloneMark)] = &[
    (errors::ERROR_DATA, CloneMark::Error),
    (errors::PARAMETER_MAP, CloneMark::Arguments),
    (b"regexpCode", CloneMark::RegExp),
    (b"regexpSource", CloneMark::RegExp),
    (b"regexpFlags", CloneMark::RegExp),
    (b"regexpIteratorMatcher", CloneMark::RegExpStringIterator),
    (b"regexpIteratorInput", CloneMark::RegExpStringIterator),
    (b"regexpIteratorFlags", CloneMark::RegExpStringIterator),
    (iterator_helpers::WRAPPED_RECORD, CloneMark::WrappedIterator),
    (iterator_helpers::HELPER_STATE, CloneMark::IteratorHelper),
    (intl::INTL_STATE, CloneMark::Intl),
    (b"intlBound", CloneMark::Intl),
];

/// Optional `structuredClone`. Its walk links with the unit that supplies
/// it, and so does what the realm does only for it: both entries reach the
/// realm through the unit, so a product without the unit holds neither.
pub trait CloneProvider: Sync {
    /// Gives the global object of a program that names the unit its
    /// function (`Realm::define_structured_clone`).
    fn install(&self, realm: &mut Realm, global: V) -> Run<()>;
    /// One call of the function (`CloneContext::call`).
    fn call(&self, cx: &mut CloneContext<'_>, args: &[V]) -> Run<V>;
}

pub struct CloneContext<'a> {
    realm: &'a mut Realm,
    host: &'a mut dyn Host,
}

pub(super) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "StructuredClone")
}

impl Realm {
    pub fn with_structured_clone(mut self, provider: &'static dyn CloneProvider) -> Self {
        self.state.cloner = Some(provider);
        self
    }

    /// The unit gives the global object its function. `load` has refused a
    /// program that names the unit where none is linked, so the slot is
    /// full here and in `structured_clone`; neither builds the refusal.
    #[inline(always)]
    pub(super) fn install_structured_clone(&mut self, global: V) -> Run<()> {
        match self.state.cloner {
            Some(provider) => provider.install(self, global),
            None => Err(type_error()),
        }
    }

    /// Defines the global function; a provider's `install` is its caller.
    pub fn define_structured_clone(&mut self, global: V) -> Run<()> {
        self.root(global)?;
        let name = Op::StructuredClone.name().as_bytes();
        let identity = V::builtin("structured-clone", name).ok_or_else(type_error)?;
        let function = self.builtin_function(identity, name, 1)?;
        self.named_hidden(global, name, function)
    }

    #[inline(always)]
    pub(super) fn structured_clone(&mut self, args: &[V], host: &mut dyn Host) -> Run<V> {
        match self.state.cloner {
            Some(provider) => provider.call(&mut CloneContext { realm: self, host }, args),
            None => Err(type_error()),
        }
    }
}

impl CloneContext<'_> {
    /// Every handle kind, in the order of their codes.
    pub fn handle_kinds() -> impl Iterator<Item = HandleKind> {
        (0..=u8::MAX).map_while(K::decode)
    }

    /// Runs one call's walk over its value and its options. The call
    /// without a value is a `TypeError`; the roots and scratch the walk
    /// leaves are released when it answers.
    pub fn call(&mut self, args: &[V], walk: impl FnOnce(&mut Self, V, V) -> Run<V>) -> Run<V> {
        let Some(&value) = args.first() else {
            return Err(type_error());
        };
        let options = core_builtin::arg(args, 1);
        let (roots, scratch) = (self.realm.roots.len(), self.realm.scratch);
        let result = walk(self, value, options);
        self.realm.roots.truncate(roots);
        self.realm.scratch = scratch;
        result
    }

    /// One unit of fuel a unit of the walk's own work, before the work,
    /// paid through the work meter in batches of 1,024.
    pub fn pay(&mut self, units: usize) -> Run<()> {
        let mut left = units;
        while left > 0 {
            let batch = left.min(work::BATCH / 4);
            self.realm.pay_work(4 * batch)?;
            left -= batch;
        }
        Ok(())
    }

    /// Charges native storage the walk holds until `release`.
    pub fn hold(&mut self, bytes: usize) -> Run<()> {
        self.realm.reserve(bytes)?;
        self.realm.scratch = self.realm.scratch.checked_add(bytes).ok_or_else(oom)?;
        Ok(())
    }

    pub fn root(&mut self, value: V) -> Run<()> {
        self.realm.root(value)
    }

    pub fn roots(&self) -> usize {
        self.realm.roots.len()
    }

    /// Drops the roots above `roots` and `held` bytes of native storage.
    pub fn release(&mut self, roots: usize, held: usize) {
        self.realm.roots.truncate(roots);
        self.realm.scratch = self.realm.scratch.saturating_sub(held);
    }

    /// What serialization makes of `value`. Each handle kind and each mark
    /// is named: neither match has an arm for what it does not list, so a
    /// kind added to either enumeration is given its outcome here.
    pub fn kind(&mut self, value: V) -> Run<CloneKind> {
        if self.realm.is_callable(value) {
            return Ok(CloneKind::Refused("a function"));
        }
        let Some((kind, _)) = value.reference() else {
            return Ok(CloneKind::Primitive);
        };
        Ok(match kind {
            K::String | K::BigInt => CloneKind::Primitive,
            K::Symbol => CloneKind::Refused("a symbol"),
            K::PrimitiveBox => {
                if self
                    .realm
                    .primitive_value(value)?
                    .handle_id(K::Symbol)
                    .is_some()
                {
                    CloneKind::Refused("a symbol object")
                } else {
                    CloneKind::Boxed
                }
            }
            K::Date => CloneKind::Date,
            K::ArrayBuffer => CloneKind::Buffer,
            K::TypedArray => CloneKind::View,
            K::Map => CloneKind::Map,
            K::Set => CloneKind::Set,
            K::Array => CloneKind::Array,
            K::Object | K::Instance => match self.mark(value)? {
                CloneMark::Plain => CloneKind::Plain,
                CloneMark::Error => CloneKind::Error,
                CloneMark::RegExp => CloneKind::RegExp,
                CloneMark::HostRecord => CloneKind::Refused("a host record"),
                CloneMark::Arguments => CloneKind::Refused("an arguments object"),
                CloneMark::Intl => CloneKind::Refused("an Intl object"),
                CloneMark::RegExpStringIterator
                | CloneMark::WrappedIterator
                | CloneMark::IteratorHelper => CloneKind::Refused("an iterator"),
                CloneMark::Unlisted => CloneKind::Refused("an object with an internal slot"),
            },
            K::WeakMap | K::WeakSet => CloneKind::Refused("a weak collection"),
            K::WeakRef => CloneKind::Refused("a weak reference"),
            K::FinalizationRegistry => CloneKind::Refused("a finalization registry"),
            K::Promise => CloneKind::Refused("a promise"),
            K::Proxy => CloneKind::Refused("a proxy"),
            K::ModuleNamespace => CloneKind::Refused("a module namespace"),
            K::RecordView => CloneKind::Refused("a host record"),
            K::Iterator => CloneKind::Refused("an iterator"),
            K::Generator | K::AsyncGenerator => CloneKind::Refused("a generator"),
            K::Closure | K::NativeFn | K::BuiltinFn | K::BoundFn | K::Class => {
                CloneKind::Refused("a function")
            }
            // Records of the realm, which no value a script holds names.
            K::Cell
            | K::Getter
            | K::Slots
            | K::Enumeration
            | K::Suspended
            | K::IteratorRecord
            | K::AsyncRequest => CloneKind::Refused("a record of the realm"),
        })
    }

    /// What marks `value`, an ordinary object or instance. The keys of its
    /// private bag are read where they are stored, a unit of fuel a key,
    /// paid before the read.
    pub fn mark(&mut self, value: V) -> Run<CloneMark> {
        let Some((K::Object | K::Instance, id)) = value.reference() else {
            return Err(type_error());
        };
        if self.realm.state.views.contains_key(&id) {
            return Ok(CloneMark::HostRecord);
        }
        let Some(&bag) = self.realm.state.private.get(&id) else {
            return Ok(CloneMark::Plain);
        };
        self.pay(self.realm.field_count(bag)?)?;
        let r = &*self.realm;
        let mut mark = CloneMark::Plain;
        let mut slot = |name: &[u8]| {
            let named = SLOTS
                .iter()
                .find(|(slot, _)| *slot == name)
                .map_or(CloneMark::Unlisted, |&(_, mark)| mark);
            if mark == CloneMark::Plain {
                mark = named;
            } else if mark != named {
                mark = CloneMark::Unlisted;
            }
        };
        // A key stored as a word is a symbol, which names a private field,
        // or a string.
        let name_of = |key: V| -> Run<Option<&[u8]>> {
            if r.kind_matches(key, K::Symbol) {
                return Ok(None);
            }
            r.state.heap.bytes(key).map(Some)
        };
        let shape = r.object_shape(bag)?;
        if shape == DICTIONARY {
            for key in r.state.heap.words(bag)?.skip(1).step_by(2) {
                if let Some(name) = name_of(key)? {
                    slot(name);
                }
            }
        } else {
            r.state.shapes.find_slot(shape, |key| {
                match key {
                    ShapeKey::Name(name) => slot(name),
                    ShapeKey::Symbol(bits) => {
                        if let Some(name) = name_of(V::word(*bits))? {
                            slot(name);
                        }
                    }
                    ShapeKey::Retired => return Err(type_error()),
                }
                Ok(false)
            })?;
        }
        Ok(mark)
    }

    /// The memory of one clone: a map from each source to its clone, which
    /// keeps both alive while the walk runs.
    pub fn memory(&mut self) -> Run<V> {
        let map = self
            .realm
            .collection_new(Op::NewMap, V::UNDEFINED, self.host)?;
        self.realm.root(map)?;
        Ok(map)
    }

    pub fn remember(&mut self, memory: V, source: V, clone: V) -> Run<()> {
        self.realm.insert_row(memory, source, clone)
    }

    pub fn recall(&mut self, memory: V, source: V) -> Run<Option<V>> {
        match self.realm.probe(memory, source)? {
            (_, Some(slot)) => self.realm.word(memory, K::Map, slot + 1).map(Some),
            _ => Ok(None),
        }
    }

    /// The enumerable own string keys in the order serialization reads
    /// them, rooted; the count is what `release` gives back, eight bytes a key.
    pub fn keys(&mut self, object: V) -> Run<Vec<V>> {
        let keys = self.realm.property_keys(object, false, true)?;
        self.realm.root_all(&keys)?;
        self.hold(keys.len().checked_mul(8).ok_or_else(oom)?)?;
        Ok(keys)
    }

    pub fn has_own(&mut self, object: V, key: V) -> Run<bool> {
        Ok(self
            .realm
            .internal_descriptor(object, key, self.host)?
            .is_some())
    }

    /// Reads a property as script would: an accessor's getter runs.
    pub fn get(&mut self, object: V, key: V) -> Run<V> {
        self.realm.get_value(object, Key::Word(key), self.host)
    }

    /// CreateDataProperty on a clone, which is an ordinary object or array
    /// that only this walk has written: an element is set and any other key
    /// is stored, each as an assignment to an own property does it.
    pub fn define(&mut self, object: V, key: V, value: V) -> Run<()> {
        if object.handle_id(K::Array).is_some() {
            if let Some(index) = self.realm.element_index(key)? {
                if index < u32::MAX as usize {
                    return self.realm.array_set(object, index, value);
                }
            }
        }
        self.realm.store_property(object, key, value)
    }

    pub fn object(&mut self) -> Run<V> {
        self.realm.standard_prototype()?;
        self.realm.empty_object()
    }

    pub fn array(&mut self) -> Run<V> {
        self.realm.record(K::Array, &[], None)
    }

    pub fn array_length(&self, array: V) -> Run<usize> {
        self.realm.array_length(array)
    }

    /// Gives a clone the length its source had when it was visited.
    pub fn set_array_length(&mut self, array: V, length: usize) -> Run<()> {
        if self.realm.array_length(array)? < length {
            self.realm.resize_array(array, length)?;
        }
        Ok(())
    }

    pub fn boxed(&mut self, source: V) -> Run<V> {
        let inner = self.realm.primitive_value(source)?;
        self.realm.box_primitive(inner)
    }

    pub fn date(&mut self, source: V) -> Run<V> {
        let time = self.realm.word(source, K::Date, 0)?;
        self.realm.record(K::Date, &[time], None)
    }

    /// The bytes of the matcher program a clone of `source` copies.
    pub fn regexp_bytes(&mut self, source: V) -> Run<usize> {
        let (_, _, code) = self.realm.regexp_record(source)?.ok_or_else(type_error)?;
        Ok(code.len())
    }

    /// A `RegExp` with the source's pattern, flags and matcher program. The
    /// program's room is asked for before a byte of it is copied, so a clone
    /// that does not fit refuses with nothing made and nothing copied.
    pub fn regexp(&mut self, source: V) -> Run<V> {
        let (text, flags, code) = self.realm.regexp_record(source)?.ok_or_else(type_error)?;
        self.realm
            .ensure(|r| r.state.heap.additional(code.len(), true, None))?;
        self.realm.regexp_new(text, flags, code.to_vec())
    }

    pub fn buffer_state(&self, buffer: V) -> Run<CloneBuffer> {
        let r = &*self.realm;
        let bounds = r.buffer_bounds(buffer)?;
        let detached = r.state.heap.get(buffer)?.detached;
        Ok(CloneBuffer {
            shared: bounds.shared,
            detached,
            bytes: if detached {
                0
            } else {
                r.state.heap.bytes(buffer)?.len()
            },
        })
    }

    /// A buffer with a copy of the source's bytes and its bounds.
    pub fn buffer(&mut self, source: V) -> Run<V> {
        let r = &mut *self.realm;
        let bounds = r.buffer_bounds(source)?;
        let length = r.buffer_bytes(source)?.len();
        let row = if bounds == BufferBounds::default() {
            0
        } else {
            32
        };
        r.ensure(|r| {
            r.state
                .heap
                .additional(length, true, None)
                .saturating_add(row)
        })?;
        let bytes: HostBuffer = r.buffer_bytes(source)?.into();
        let buffer = r.buffer(bytes, false)?;
        if row != 0 {
            let id = buffer.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
            r.state.heap.bounds.insert(id, bounds);
        }
        Ok(buffer)
    }

    /// An empty buffer with the source's bounds, which `transfer` fills.
    pub fn transfer_target(&mut self, source: V) -> Run<V> {
        let bounds = self.realm.buffer_bounds(source)?;
        self.realm.allocate_bounded_buffer(0, bounds)
    }

    /// Moves the source's bytes to `target` and detaches the source. It
    /// reserves nothing: the bytes leave one record as they enter the other.
    pub fn transfer(&mut self, source: V, target: V) -> Run<()> {
        let heap = &mut self.realm.state.heap;
        let entry = heap.get(source)?;
        let Location::Large(backing) = &entry.loc else {
            return Err(type_error());
        };
        let (bytes, host_backing) = (backing.clone(), entry.host_backing);
        heap.detach(source)?;
        heap.put(K::ArrayBuffer, Payload::Buffer(bytes), Some(target))?;
        heap.entry_mut(target)?.host_backing = host_backing;
        Ok(())
    }

    /// A view's buffer, or `None` when the view is detached or out of bounds.
    pub fn view_buffer(&self, view: V) -> Run<Option<V>> {
        let (resolved, bytes) = self.realm.view_bytes(view)?;
        Ok(bytes.is_some().then_some(resolved.buffer))
    }

    /// A view of `buffer` with the source's element kind, offset and length.
    pub fn view(&mut self, source: V, buffer: V) -> Run<V> {
        let r = &mut *self.realm;
        let word = |i| r.word(source, K::TypedArray, i);
        let words = [buffer, word(1)?, word(2)?, word(3)?];
        r.record(K::TypedArray, &words, None)
    }

    pub fn map(&mut self) -> Run<V> {
        self.realm
            .collection_new(Op::NewMap, V::UNDEFINED, self.host)
    }

    pub fn set(&mut self) -> Run<V> {
        self.realm
            .collection_new(Op::NewSet, V::UNDEFINED, self.host)
    }

    /// The entries of a map as key then value, or the values of a set, in
    /// insertion order, rooted; `release` gives back eight bytes a value.
    pub fn entries(&mut self, collection: V) -> Run<Vec<V>> {
        let map = self.realm.kind_matches(collection, K::Map);
        let mut entries = Vec::new();
        let mut index = 0;
        loop {
            let (Some(key), next) = self.realm.next_row(collection, index, 0)? else {
                break;
            };
            self.hold(if map { 16 } else { 8 })?;
            entries.push(key);
            if map {
                let (value, _) = self.realm.next_row(collection, index, 1)?;
                entries.push(value.ok_or_else(type_error)?);
            }
            index = next;
        }
        self.realm.root_all(&entries)?;
        Ok(entries)
    }

    pub fn insert(&mut self, collection: V, key: V, value: V) -> Run<()> {
        self.realm.insert_row(collection, key, value)
    }

    /// An error of the source's kind with its message and stack. Reading the
    /// name runs a getter, and a message that is an object is converted.
    pub fn error(&mut self, source: V) -> Run<V> {
        let r = &mut *self.realm;
        let name = r.get_value(source, Key::Name(b"name"), self.host)?;
        r.root(name)?;
        const KEPT: [&[u8]; 6] = [
            b"EvalError",
            b"RangeError",
            b"ReferenceError",
            b"SyntaxError",
            b"TypeError",
            b"URIError",
        ];
        let class = if r.kind_matches(name, K::String) {
            let bytes = r.state.heap.bytes(name)?;
            KEPT.into_iter().find(|kept| *kept == bytes)
        } else {
            None
        }
        .unwrap_or(b"Error");
        let key = r.text(b"message")?;
        r.root(key)?;
        let message = match r.internal_descriptor(source, key, self.host)? {
            Some(own) if own.value.handle_id(K::Getter).is_none() => {
                let text = r.to_string(own.value, self.host)?;
                r.root(text)?;
                Some(text)
            }
            _ => None,
        };
        let stack = match source
            .reference()
            .and_then(|(_, id)| r.state.private.get(&id))
        {
            Some(&bag) => r
                .property(bag, Key::Name(errors::ERROR_DATA))?
                .map(|(_, value)| value),
            None => None,
        };
        let identity = V::builtin("errors", class).ok_or_else(type_error)?;
        let class = r.error_class(identity)?;
        let prototype = r.word(class, K::Class, 2)?;
        let object = r.instance(prototype)?;
        r.root(object)?;
        if let Some(message) = message {
            r.named_hidden(object, b"message", message)?;
        }
        let bag = r.private_bag(object)?;
        r.named_hidden(bag, errors::ERROR_DATA, stack.unwrap_or(V::bool(true)))?;
        Ok(object)
    }

    /// The `transfer` member of the options, each entry rooted. Reading it
    /// and iterating it run script, as the conversion of the argument does.
    pub fn transfers(&mut self, options: V) -> Run<Vec<V>> {
        let r = &mut *self.realm;
        if matches!(options, V::UNDEFINED | V::NULL) {
            return Ok(Vec::new());
        }
        if !options.is_object() {
            return Err(type_error());
        }
        let list = r.get_value(options, Key::Name(b"transfer"), self.host)?;
        if list == V::UNDEFINED {
            return Ok(Vec::new());
        }
        if !list.is_object() {
            return Err(type_error());
        }
        r.root(list)?;
        let mut iterator = r.iterator(list, false, self.host)?;
        let mut entries = Vec::new();
        while let Some(entry) = r.next_value(&mut iterator, self.host)? {
            if !entry.is_object() {
                return Err(type_error());
            }
            r.root(entry)?;
            let hold = r.scratch.checked_add(8).ok_or_else(oom)?;
            r.reserve(8)?;
            r.scratch = hold;
            entries.push(entry);
        }
        Ok(entries)
    }

    pub fn is_buffer(&self, value: V) -> bool {
        self.realm.kind_matches(value, K::ArrayBuffer)
    }

    /// The `DataCloneError` for a value serialization refuses: an `Error`
    /// whose own `name` is `DataCloneError` and whose `code` is 25.
    pub fn refuse(&mut self, what: &str) -> Failure {
        let text = format!("{what} could not be cloned");
        let made = (|| {
            let r = &mut *self.realm;
            r.thrown = None;
            let object = r.thrown_value(&format!("Error: {text}"))?;
            r.root(object)?;
            let name = r.text(b"DataCloneError")?;
            r.named_hidden(object, b"name", name)?;
            r.named_hidden(object, b"code", V::int(25))?;
            r.thrown = Some(object);
            Ok(())
        })();
        match made {
            Ok(()) => Failure::Thrown(format!("DataCloneError: {text}").into()),
            Err(failure) => failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHost;
    impl Host for NoHost {
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
            panic!("unexpected host call")
        }

        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected host request")
        }
    }

    /// What the seam makes of an ordinary object whose private bag holds
    /// `slots`, and the fuel reading the bag spent.
    fn marked(slots: &[&[u8]], fields: usize) -> (CloneMark, CloneKind, u64) {
        let mut r = Realm::new(Limits::default(), SessionInputs::default());
        r.remaining = 1_000_000;
        let object = r.empty_object().unwrap();
        r.root(object).unwrap();
        for slot in slots {
            r.mark_slot(object, slot).unwrap();
        }
        for field in 0..fields {
            let name = r.text(format!("#f{field}").as_bytes()).unwrap();
            let key = r.record(K::Symbol, &[name], None).unwrap();
            let bag = r.private_bag(object).unwrap();
            r.store_property(bag, key, V::int(1)).unwrap();
        }
        let before = r.remaining;
        let mut cx = CloneContext {
            realm: &mut r,
            host: &mut NoHost,
        };
        let mark = cx.mark(object).unwrap();
        let spent = before - cx.realm.remaining;
        (mark, cx.kind(object).unwrap(), spent)
    }

    /// An object is plain only when its bag holds no internal slot. A slot
    /// the table does not list refuses it, and so do the slots of two marks;
    /// the seeds are the bags that are plain or of one mark, which the same
    /// reading tells apart, and each key read is a unit of fuel.
    #[test]
    fn seeded_an_internal_slot_the_table_does_not_list_refuses_its_object() {
        let unlisted = CloneKind::Refused("an object with an internal slot");
        assert_eq!(
            marked(&[b"slotOfALaterKind"], 0),
            (CloneMark::Unlisted, unlisted, 1)
        );
        assert_eq!(
            marked(&[errors::ERROR_DATA, b"regexpCode"], 0),
            (CloneMark::Unlisted, unlisted, 2)
        );
        assert_eq!(
            marked(&[errors::ERROR_DATA, b"slotOfALaterKind"], 3),
            (CloneMark::Unlisted, unlisted, 5)
        );
        assert_eq!(marked(&[], 0), (CloneMark::Plain, CloneKind::Plain, 0));
        assert_eq!(marked(&[], 20), (CloneMark::Plain, CloneKind::Plain, 20));
        assert_eq!(
            marked(&[errors::ERROR_DATA], 2),
            (CloneMark::Error, CloneKind::Error, 3)
        );
        for (slot, mark) in SLOTS {
            assert_eq!(marked(&[slot], 0).0, *mark);
            assert_ne!(*mark, CloneMark::Plain);
            assert_ne!(*mark, CloneMark::Unlisted);
        }
        // The list of marks is the enumeration, in order, and every mark
        // but the three no slot gives is some slot's.
        for (at, mark) in CloneMark::ALL.into_iter().enumerate() {
            assert_eq!(mark as usize, at);
            let given = SLOTS.iter().any(|(_, of)| *of == mark);
            let slotless = matches!(
                mark,
                CloneMark::Plain | CloneMark::HostRecord | CloneMark::Unlisted
            );
            assert_ne!(given, slotless, "{mark:?}");
        }
    }
}
