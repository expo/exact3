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

const NATIVE: u64 = 0x7ffe_0000_0000_0000;
const NAN: u64 = 0x7ff8_0000_0000_0000;
const HANDLE: u64 = 0x7ffd_0000_0000_0000;

/// What each encoding of the value word answers from its own questions.
macro_rules! derived {
    () => {
        impl JsValue {
            pub(crate) fn builtin(group: &str, name: &[u8]) -> Option<Self> {
                exact_js_builtins_core::resolve(group, name).map(Self::core_method)
            }
            pub(crate) fn core_operation(
                self,
            ) -> Option<(
                exact_js_builtins_core::Group,
                exact_js_builtins_core::Operation,
            )> {
                exact_js_builtins_core::identity(self.core_id()?)
            }
            pub(crate) fn native(self) -> Option<(&'static str, &'static str)> {
                exact_js_builtins_core::method(self.core_id()?)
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
                    || self.intl_id().is_some()
                    || self == Self::NULL
                    || self == Self::UNDEFINED
            }
        }
    };
}
use derived;

/// The value word (LLP 1189 §12.4): the encoding the engine runs on. Each
/// encoding gives the same 64 bits to a record and an image, and the same
/// answer to every question, which `tests` holds each to.
#[path = "value_packed.rs"]
mod packed;
pub use packed::JsValue;
/// The encoding measured against it. No build runs on it: it is kept under
/// test, at the same answers, for the stage that gives a record an address
/// and can then read a pointer field against the packed word again.
#[cfg(test)]
#[allow(dead_code)]
#[path = "value_typed.rs"]
mod typed;

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
