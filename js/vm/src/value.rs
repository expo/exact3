//! The page ABI stores these words in little-endian order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HandleKind {
    Object,
    Array,
    String,
    Closure,
    Cell,
    ArrayBuffer,
    TypedArray,
    Promise,
    Map,
    Set,
    WeakMap,
    WeakSet,
    WeakRef,
    FinalizationRegistry,
    RecordView,
    Iterator,
    NativeFn,
    Class,
    Instance,
    Getter,
    Symbol,
    Slots,
    BuiltinFn,
    BoundFn,
    PrimitiveBox,
    Enumeration,
    Generator,
    Suspended,
    IteratorRecord,
    AsyncGenerator,
    AsyncRequest,
    Proxy,
    BigInt,
    Date,
    ModuleNamespace,
}
impl HandleKind {
    pub(crate) fn decode(n: u8) -> Option<Self> {
        use HandleKind::*;
        [
            Object,
            Array,
            String,
            Closure,
            Cell,
            ArrayBuffer,
            TypedArray,
            Promise,
            Map,
            Set,
            WeakMap,
            WeakSet,
            WeakRef,
            FinalizationRegistry,
            RecordView,
            Iterator,
            NativeFn,
            Class,
            Instance,
            Getter,
            Symbol,
            Slots,
            BuiltinFn,
            BoundFn,
            PrimitiveBox,
            Enumeration,
            Generator,
            Suspended,
            IteratorRecord,
            AsyncGenerator,
            AsyncRequest,
            Proxy,
            BigInt,
            Date,
            ModuleNamespace,
        ]
        .get(n as usize)
        .copied()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct JsValue(u64);
const NATIVE: u64 = 0x7ffe_0000_0000_0000;
const NAN: u64 = 0x7ff8_0000_0000_0000;
const HANDLE: u64 = 0x7ffd_0000_0000_0000;
impl JsValue {
    pub(crate) const HOLE: Self = Self(0x7fff000000000000);
    pub const UNDEFINED: Self = Self(0x7ff9_0000_0000_0000);
    pub const NULL: Self = Self(0x7ffa_0000_0000_0000);
    pub fn bool(b: bool) -> Self {
        Self(0x7ffb_0000_0000_0000 | b as u64)
    }
    pub const fn int(n: i32) -> Self {
        Self(0x7ffc_0000_0000_0000 | n as u32 as u64)
    }
    pub fn number(n: f64) -> Self {
        Self(if n.is_nan() { NAN } else { n.to_bits() })
    }
    pub(super) fn builtin(group: &str, name: &[u8]) -> Option<Self> {
        exact_js_builtins_core::resolve(group, name).map(Self::core_method)
    }
    pub(super) fn core_method(id: u16) -> Self {
        Self(NATIVE + u64::from(id))
    }
    pub(super) fn core_id(self) -> Option<u16> {
        self.0.checked_sub(NATIVE)?.try_into().ok()
    }
    pub(super) fn core_operation(
        self,
    ) -> Option<(
        exact_js_builtins_core::Group,
        exact_js_builtins_core::Operation,
    )> {
        exact_js_builtins_core::identity(self.core_id()?)
    }
    pub(super) fn native(self) -> Option<(&'static str, &'static str)> {
        exact_js_builtins_core::method(self.core_id()?)
    }
    pub fn typed_method(id: u16) -> Self {
        Self(NATIVE + 0x10000 + u64::from(id))
    }
    pub(crate) fn typed_id(self) -> Option<u16> {
        self.0.checked_sub(NATIVE + 0x10000)?.try_into().ok()
    }
    pub fn bits(self) -> u64 {
        self.0
    }
    pub(crate) fn word(n: u64) -> Self {
        Self(n)
    }
    pub fn handle(kind: HandleKind, id: u32) -> Self {
        Self(HANDLE | (kind as u64) << 32 | id as u64)
    }
    pub fn reference(self) -> Option<(HandleKind, u32)> {
        if self.0 >> 40 != HANDLE >> 40 {
            return None;
        }
        Some((HandleKind::decode((self.0 >> 32) as u8)?, self.0 as u32))
    }
    pub(crate) fn handle_id(self, kind: HandleKind) -> Option<u32> {
        (self.0 >> 32 == (HANDLE >> 32 | kind as u64)).then_some(self.0 as u32)
    }
    pub fn as_number(self) -> Option<f64> {
        if self.0 >> 32 == 0x7ffc_0000 {
            return Some(self.0 as i32 as f64);
        }
        let n = f64::from_bits(self.0);
        (!n.is_nan() || self.0 == NAN).then_some(n)
    }
    pub fn as_bool(self) -> Option<bool> {
        if self == Self::bool(true) {
            Some(true)
        } else if self == Self::bool(false) {
            Some(false)
        } else {
            None
        }
    }
    pub fn is_object(self) -> bool {
        self.native().is_some()
            || self.typed_id().is_some()
            || self.reference().is_some_and(|(k, _)| {
                !matches!(
                    k,
                    HandleKind::String | HandleKind::Symbol | HandleKind::BigInt
                )
            })
    }
    pub(crate) fn valid_immediate(self) -> bool {
        self.as_number().is_some()
            || self.as_bool().is_some()
            || self.native().is_some()
            || self.typed_id().is_some()
            || self == Self::NULL
            || self == Self::UNDEFINED
    }
}
