//! Link seam for LLP 1189 D7. State lives in traced realm records.
use super::*;
use heap::type_error;
use seam::Key;

#[derive(Clone, Copy)]
pub struct IntlMember {
    pub id: u16,
    pub name: &'static [u8],
    pub length: i32,
    pub getter: bool,
}

pub struct IntlClass {
    pub constructor: IntlMember,
    pub tag: &'static [u8],
    pub statics: &'static [IntlMember],
    pub methods: &'static [IntlMember],
}

pub trait IntlProvider: Sync {
    /// Identifies the algorithms, data version and selected locale slices.
    fn data_id(&self) -> [u8; 32];
    fn image_id(&self, _schedule: u32) -> [u8; 32] {
        self.data_id()
    }
    fn functions(&self) -> &'static [IntlMember];
    fn classes(&self) -> &'static [IntlClass];
    fn call(
        &self,
        cx: &mut IntlContext<'_>,
        id: u16,
        receiver: V,
        args: &[V],
        construct: bool,
    ) -> Run<V>;

    fn primitive(
        &self,
        cx: &mut IntlContext<'_>,
        operation: IntlPrimitive,
        receiver: V,
        args: &[V],
    ) -> Run<V>;

    /// Accepts the session's recorded inputs when a realm selecting the unit is created or
    /// restored: a session zone without rules must be one the slice holds. Names what is wrong.
    fn admit(&self, inputs: &SessionInputs) -> Result<(), String>;

    /// Accepts the private state of an instance of `class` read from an image, or names what
    /// is wrong with it. Every state an accepted image holds is one the provider's operations
    /// handle without panicking.
    fn validate(&self, state: &mut dyn IntlState, class: u16, value: V) -> Result<(), String>;
}

struct StateView<'a>(&'a mut Realm);

impl IntlState for StateView<'_> {
    #[cold]
    #[inline(never)]
    fn field(&mut self, record: V, key: &str) -> Option<V> {
        if !self.0.kind_matches(record, K::Object) {
            return None;
        }
        let (_, value) = self.0.property(record, Key::Name(key.as_bytes())).ok()??;
        let accessor = value
            .reference()
            .is_some_and(|(kind, _)| matches!(kind, K::Getter));
        (!accessor).then_some(value)
    }

    #[cold]
    #[inline(never)]
    fn text(&mut self, value: V) -> Option<String> {
        if !self.0.kind_matches(value, K::String) {
            return None;
        }
        let bytes = self.0.state.heap.bytes(value).ok()?;
        std::str::from_utf8(bytes).ok().map(str::to_owned)
    }

    #[cold]
    #[inline(never)]
    fn units(&mut self, value: V) -> Option<usize> {
        if !self.0.kind_matches(value, K::String) {
            return None;
        }
        self.0.regexp_len(value).ok()
    }

    #[cold]
    #[inline(never)]
    fn elements(&mut self, value: V) -> Option<Vec<V>> {
        let len = self.0.array_length(value).ok()?;
        (0..len)
            .map(|i| self.0.array_element(value, i).ok())
            .collect()
    }
}

impl Realm {
    /// Checks every Intl instance's private state in a restored realm with its provider. The
    /// reads are not charged: a restored realm spends what the live one spent.
    #[cold]
    #[inline(never)]
    pub(super) fn validate_intl_states(&mut self) -> Result<(), Refusal> {
        let Some(provider) = self.state.intl else {
            return Ok(());
        };
        let fuel = (self.remaining, self.state.fuel);
        let bags: Vec<V> = self.state.private.values().copied().collect();
        let mut result = Ok(());
        for bag in bags {
            let mut view = StateView(self);
            let Some(record) = view.field(bag, "intlState") else {
                continue;
            };
            let checked = match view.elements(record).as_deref() {
                Some(&[class, state]) => match class.as_number() {
                    Some(n) if n.fract() == 0. && (0. ..=f64::from(u16::MAX)).contains(&n) => {
                        provider.validate(&mut view, n as u16, state)
                    }
                    _ => Err("class identity".into()),
                },
                _ => Err("state record".into()),
            };
            if let Err(why) = checked {
                result = Err(Refusal::new(
                    "InvalidEncoding",
                    format!("Intl class state: {why}"),
                ));
                break;
            }
        }
        (self.remaining, self.state.fuel) = fuel;
        result
    }
}

/// A read-only view of an instance's private state in a restored image, for validation.
/// Reads take no fuel and allocate nothing; a missing, accessor or mistyped value reads as
/// `None`.
pub trait IntlState {
    fn field(&mut self, record: V, key: &str) -> Option<V>;
    fn text(&mut self, value: V) -> Option<String>;
    /// The length in UTF-16 code units of any string, unpaired surrogates included.
    fn units(&mut self, value: V) -> Option<usize>;
    fn elements(&mut self, value: V) -> Option<Vec<V>>;
}

#[derive(Clone, Copy)]
pub enum IntlPrimitive {
    DateTime,
    Date,
    Time,
    Number,
    Compare,
    /// Validates the locale list of a locale-sensitive case mapping; the mapping is the VM's.
    CaseLocales,
}

pub struct IntlContext<'a> {
    realm: &'a mut Realm,
    host: &'a mut dyn Host,
}

const CLASS_BASE: u32 = (1 << 18) | (1 << 16);
pub(super) const INTL_STATE: &[u8] = b"intlState";

pub(super) fn unlinked() -> Refusal {
    Refusal::new("builtin.unlinked", "Intl")
}

pub(super) fn rebound() -> Refusal {
    Refusal::new(
        "intl.rebound",
        "Intl data identity is bound when the program loads; restore an image into a realm with the new provider",
    )
}

/// Stands in for a provider once another was offered after load: it refuses every operation.
struct Rebound;

static REBOUND: Rebound = Rebound;

pub(super) fn is_rebound(provider: &'static dyn IntlProvider) -> bool {
    std::ptr::addr_eq(provider, &REBOUND as &dyn IntlProvider)
}

impl IntlProvider for Rebound {
    fn data_id(&self) -> [u8; 32] {
        [0xff; 32]
    }
    fn functions(&self) -> &'static [IntlMember] {
        &[]
    }
    fn classes(&self) -> &'static [IntlClass] {
        &[]
    }
    fn call(&self, _: &mut IntlContext<'_>, _: u16, _: V, _: &[V], _: bool) -> Run<V> {
        Err(rebound().into())
    }
    fn primitive(&self, _: &mut IntlContext<'_>, _: IntlPrimitive, _: V, _: &[V]) -> Run<V> {
        Err(rebound().into())
    }
    fn admit(&self, _: &SessionInputs) -> Result<(), String> {
        Err(rebound().message)
    }
    fn validate(&self, _: &mut dyn IntlState, _: u16, _: V) -> Result<(), String> {
        Err(rebound().message)
    }
}

/// The schedule whose internationalisation state a program of `schedule`
/// has. The compiled forms' schedule changes only the compiler (LLP 1189
/// §12.5), so it has the state of the schedules before the authors', the
/// one schedule that negotiates the collator locale.
pub(crate) fn intl_schedule(schedule: u32) -> u32 {
    use exact_js_vm_api::bytecode::AUTHORING_SCHEDULE;
    if schedule > AUTHORING_SCHEDULE {
        AUTHORING_SCHEDULE - 1
    } else {
        schedule
    }
}

impl Realm {
    /// Links the provider. Once a program that selects the unit has loaded, the provider is
    /// bound: offering one with another data identity makes every later Intl operation and
    /// image refuse by name.
    pub fn with_intl(mut self, provider: &'static dyn IntlProvider) -> Self {
        let bound = self.intl_selected().then_some(self.state.intl).flatten();
        match bound {
            Some(old)
                if old.image_id(intl_schedule(self.fuel_version()))
                    != provider.image_id(intl_schedule(self.fuel_version())) =>
            {
                self.state.intl = Some(&REBOUND)
            }
            _ => self.state.intl = Some(provider),
        }
        self
    }

    #[cfg(debug_assertions)]
    pub fn intl_work(&self) -> usize {
        self.intl_work
    }

    /// The most loop steps the unit took between two fuel charges since the last reading, and
    /// a reset; development builds only.
    #[cfg(debug_assertions)]
    pub fn take_intl_widest(&mut self) -> usize {
        let widest = self.intl_steps.1.max(self.intl_steps.0);
        self.intl_steps = (0, 0);
        widest
    }

    fn intl(&self) -> Run<&'static dyn IntlProvider> {
        if self.state.intl.is_some_and(is_rebound) {
            return Err(rebound().into());
        }
        self.state.intl.ok_or_else(|| unlinked().into())
    }

    pub(super) fn intl_constructor(&self, id: u16) -> Run<bool> {
        Ok(self
            .intl()?
            .classes()
            .iter()
            .any(|c| c.constructor.id == id))
    }

    pub(super) fn intl_selected(&self) -> bool {
        self.state
            .program
            .as_ref()
            .is_some_and(|p| p.0.units & BuiltinUnit::Intl as u32 != 0)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn locale_primitive(
        &mut self,
        operation: IntlPrimitive,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> Run<V> {
        let provider = self.intl()?;
        self.spend(1)?;
        self.scratch_scope(0, |realm| {
            provider.primitive(&mut IntlContext { realm, host }, operation, receiver, args)
        })
    }

    #[cold]
    #[inline(never)]
    pub(super) fn call_intl(
        &mut self,
        id: u16,
        receiver: V,
        args: &[V],
        construct: bool,
        host: &mut dyn Host,
    ) -> Run<V> {
        let provider = self.intl()?;
        if construct && !self.intl_constructor(id)? {
            return Err(type_error());
        }
        self.spend(1)?;
        self.scratch_scope(0, |realm| {
            provider.call(
                &mut IntlContext { realm, host },
                id,
                receiver,
                args,
                construct,
            )
        })
    }

    fn intl_member(&mut self, owner: V, member: IntlMember) -> Run<()> {
        let name = if member.getter {
            [b"get ".as_slice(), member.name].concat()
        } else {
            member.name.to_vec()
        };
        let method = self.builtin_function(V::intl_method(member.id), &name, member.length)?;
        self.root(method)?;
        if member.getter {
            let getter = self.record(K::Getter, &[method, V::UNDEFINED], None)?;
            self.named_flags(owner, member.name, getter, 4)
        } else {
            self.named_hidden(owner, member.name, method)
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn install_intl(&mut self, global: V) -> Run<()> {
        let provider = self.intl()?;
        let namespace = self.empty_object()?;
        self.root(namespace)?;
        let tag = self.text(b"Intl")?;
        self.symbol_member(namespace, b"toStringTag", tag, 4)?;
        for &member in provider.functions() {
            self.intl_member(namespace, member)?;
        }
        for class in provider.classes() {
            let ctor = class.constructor;
            let constructor =
                self.builtin_function(V::intl_method(ctor.id), ctor.name, ctor.length)?;
            self.root(constructor)?;
            let prototype = self.empty_object()?;
            self.root(prototype)?;
            self.named_flags(constructor, b"prototype", prototype, 0)?;
            self.named_hidden(prototype, b"constructor", constructor)?;
            let tag = self.text(class.tag)?;
            self.symbol_member(prototype, b"toStringTag", tag, 4)?;
            for &member in class.statics {
                self.intl_member(constructor, member)?;
            }
            for &member in class.methods {
                self.intl_member(prototype, member)?;
            }
            self.remember_intrinsic(CLASS_BASE + u32::from(ctor.id), prototype)?;
            self.named_hidden(namespace, ctor.name, constructor)?;
        }
        self.named_hidden(global, b"Intl", namespace)
    }
}

impl IntlContext<'_> {
    /// The schedule whose internationalisation state the program has
    /// (`intl_schedule`).
    pub fn fuel_schedule(&self) -> u32 {
        intl_schedule(self.realm.fuel_version())
    }

    pub fn inputs(&self) -> Run<&SessionInputs> {
        self.realm.allow_session_access()?;
        Ok(&self.realm.state.inputs)
    }

    pub fn pay(&mut self, units: usize) -> Run<()> {
        self.realm.spend(units as u64)?;
        #[cfg(debug_assertions)]
        {
            self.realm.intl_work = self.realm.intl_work.saturating_add(units);
            let (since, widest) = self.realm.intl_steps;
            self.realm.intl_steps = (0, widest.max(since));
        }
        Ok(())
    }

    /// Counts loop steps the unit takes, independently of what it charges; a development
    /// instrument with no effect in release.
    #[inline(always)]
    pub fn step(&mut self, _steps: usize) {
        #[cfg(debug_assertions)]
        {
            self.realm.intl_steps.0 = self.realm.intl_steps.0.saturating_add(_steps);
        }
    }

    pub fn reserve(&mut self, bytes: usize) -> Run<()> {
        self.realm.scratch_grow(&mut 0, bytes)
    }

    pub fn root(&mut self, value: V) -> Run<()> {
        self.realm.root(value)
    }

    pub fn is_string(&self, value: V) -> bool {
        self.realm.kind_matches(value, K::String)
    }

    pub fn object(&mut self, value: V) -> Run<V> {
        let object = self.realm.to_object(value)?;
        self.root(object)?;
        Ok(object)
    }

    pub fn text(&mut self, text: &str) -> Run<V> {
        self.pay(text.len())?;
        let value = self.realm.text(text.as_bytes())?;
        self.root(value)?;
        Ok(value)
    }

    pub fn string(&mut self, value: V) -> Run<String> {
        let text = self.realm.to_string(value, self.host)?;
        // The coerced string is rooted before the reservation, which can collect.
        self.root(text)?;
        let bytes = self.realm.state.heap.bytes(text)?.len();
        self.pay(bytes)?;
        self.reserve(bytes)?;
        std::str::from_utf8(self.realm.state.heap.bytes(text)?)
            .map(str::to_owned)
            .map_err(|_| Failure::Thrown("RangeError: Intl unpaired surrogate".into()))
    }

    pub fn string_value(&mut self, value: V) -> Run<V> {
        let text = self.realm.to_string(value, self.host)?;
        self.root(text)?;
        Ok(text)
    }

    pub fn units(&mut self, value: V) -> Run<Vec<u16>> {
        let bytes = self
            .realm
            .regexp_len(value)?
            .checked_mul(2)
            .ok_or_else(oom)?;
        self.reserve(bytes)?;
        self.realm.units_of(value)
    }

    /// A string from UTF-16 code units, unpaired surrogates kept.
    pub fn from_units(&mut self, units: &[u16]) -> Run<V> {
        self.pay(units.len())?;
        let value = self.realm.from_units(units)?;
        self.root(value)?;
        Ok(value)
    }

    pub fn slice(&mut self, value: V, first: usize, end: usize) -> Run<V> {
        let value = self.realm.regexp_slice(value, first, end)?;
        self.root(value)?;
        Ok(value)
    }

    pub fn number(&mut self, value: V) -> Run<f64> {
        self.realm.to_number(value, self.host)
    }

    pub fn numeric_input(&mut self, value: V) -> Run<(V, bool)> {
        let primitive = self
            .realm
            .to_primitive(value, conversions::Hint::Number, self.host)?;
        let big = primitive.handle_id(K::BigInt).is_some();
        let result = match primitive.reference() {
            Some((K::BigInt, _)) => self.realm.bigint_string(primitive, 10)?,
            Some((K::String, _)) => primitive,
            _ => V::number(self.realm.to_number(primitive, self.host)?),
        };
        self.root(result)?;
        Ok((result, big))
    }

    pub fn iterator(&mut self, value: V) -> Run<V> {
        let record = self.realm.iterator_record(value, self.host)?;
        self.root(record)?;
        Ok(record)
    }

    pub fn next(&mut self, record: V) -> Run<Option<V>> {
        let value = self.realm.iterator_take(record, true, self.host)?;
        if let Some(value) = value {
            self.root(value)?;
        }
        Ok(value)
    }

    pub fn close(&mut self, record: V) -> Run<()> {
        self.realm.close_after_rejection(record, self.host)
    }

    pub fn truth(&mut self, value: V) -> bool {
        self.realm.builtin_truthy(value)
    }

    pub fn get(&mut self, object: V, name: &[u8]) -> Run<V> {
        let value = self.realm.get_value(object, Key::Name(name), self.host)?;
        self.root(value)?;
        Ok(value)
    }

    pub fn array_length(&mut self, object: V) -> Run<u64> {
        self.realm.array_like_length(object, self.host)
    }

    pub fn index_if_present(&mut self, object: V, index: u64) -> Run<Option<V>> {
        self.pay(1)?;
        let key = V::number(index as f64);
        if self.realm.has_property(object, Key::Word(key), self.host)? {
            let value = self.realm.get_value(object, Key::Word(key), self.host)?;
            self.root(value)?;
            Ok(Some(value))
        } else {
            Ok(None)
        }
    }

    pub fn array(&mut self, values: &[V]) -> Run<V> {
        self.pay(values.len())?;
        self.realm.root_all(values)?;
        let array = self.realm.record(K::Array, values, None)?;
        self.root(array)?;
        Ok(array)
    }

    pub fn array_element(&self, array: V, index: usize) -> Run<V> {
        self.realm.array_element(array, index)
    }

    pub fn array_size(&self, array: V) -> Run<usize> {
        self.realm.array_length(array)
    }

    pub fn record(&mut self, fields: &[(&[u8], V)]) -> Run<V> {
        self.pay(fields.len())?;
        let object = self.realm.empty_object()?;
        self.root(object)?;
        for &(key, value) in fields {
            self.realm.named(object, key, value)?;
        }
        Ok(object)
    }

    pub fn data(&mut self, fields: &[(&[u8], V)]) -> Run<V> {
        let object = self.record(fields)?;
        self.realm.set_direct_proto(object, V::NULL)?;
        Ok(object)
    }

    pub fn set(&mut self, object: V, key: &[u8], value: V) -> Run<()> {
        self.realm.named(object, key, value)
    }

    pub fn iterator_result(&mut self, value: V, done: bool) -> Run<V> {
        let result = self.realm.iterator_result(value, done)?;
        self.root(result)?;
        Ok(result)
    }

    pub fn auxiliary_prototype(
        &mut self,
        id: u16,
        methods: &[IntlMember],
        iterator: Option<IntlMember>,
        iterator_tag: Option<&[u8]>,
    ) -> Run<()> {
        let key = CLASS_BASE + u32::from(id);
        if self.realm.state.intrinsics.contains_key(&key) {
            return Ok(());
        }
        let proto = self.realm.empty_object()?;
        self.root(proto)?;
        if let Some(tag) = iterator_tag {
            let parent = self.realm.iterator_prototype(false)?;
            self.realm.set_direct_proto(proto, parent)?;
            let tag = self.realm.text(tag)?;
            self.realm.symbol_member(proto, b"toStringTag", tag, 4)?;
        }
        for &method in methods {
            self.realm.intl_member(proto, method)?;
        }
        if let Some(method) = iterator {
            let function = self.realm.builtin_function(
                V::intl_method(method.id),
                method.name,
                method.length,
            )?;
            self.realm.symbol_member(proto, b"iterator", function, 5)?;
        }
        self.realm.remember_intrinsic(key, proto)
    }

    pub fn instance(&mut self, class: u16, state: V) -> Run<V> {
        self.root(state)?;
        let prototype = self
            .realm
            .state
            .intrinsics
            .get(&(CLASS_BASE + u32::from(class)))
            .copied()
            .ok_or_else(type_error)?;
        let object = self.realm.instance(prototype)?;
        self.root(object)?;
        let bag = self.realm.private_bag(object)?;
        let record = self.array(&[V::int(i32::from(class)), state])?;
        self.realm.named(bag, INTL_STATE, record)?;
        Ok(object)
    }

    pub fn state(&mut self, object: V, class: u16) -> Run<V> {
        self.optional_state(object, class)?.ok_or_else(type_error)
    }

    pub fn optional_state(&mut self, object: V, class: u16) -> Run<Option<V>> {
        let Some(bag) = object
            .reference()
            .and_then(|(_, id)| self.realm.state.private.get(&id).copied())
        else {
            return Ok(None);
        };
        let Some((_, state)) = self.realm.property(bag, Key::Name(INTL_STATE))? else {
            return Ok(None);
        };
        if self.realm.array_element(state, 0)? != V::int(i32::from(class)) {
            return Ok(None);
        }
        self.realm.array_element(state, 1).map(Some)
    }

    pub fn bound(&mut self, object: V, id: u16, length: i32) -> Run<V> {
        let bag = self.realm.private_bag(object)?;
        if let Some((_, bound)) = self.realm.property(bag, Key::Name(b"intlBound"))? {
            return Ok(bound);
        }
        let own = self.realm.empty_object()?;
        self.root(own)?;
        let name = self.text("")?;
        self.realm.function_metadata(own, name, V::int(length))?;
        let method = self
            .realm
            .builtin_function(V::intl_method(id), b"", length)?;
        self.root(method)?;
        let bound = self
            .realm
            .record(K::BoundFn, &[method, object, own], None)?;
        self.root(bound)?;
        self.realm.named(bag, b"intlBound", bound)?;
        Ok(bound)
    }
}
