#![deny(unsafe_code)]
//! Confined unsafe core selection and entry points.
//!
//! Only `raw::ops` contains `unsafe` blocks; this router and `raw::dispatch`
//! deny `unsafe_code`. `Realm::new` binds `dispatch_all` directly so size
//! probes that never select another core drop the unused variants at link time.

mod dispatch;
mod inline;
mod ops;
mod step;

use crate::{JsValue as V, Realm, Run};
use exact_js_vm_api::Host;

/// Which interpreter core a realm executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Core {
    /// Reference safe interpreter (`vm::Realm::dispatch_safe`).
    Safe,
    /// (a) Register reads and writes without bounds checks.
    Regs,
    /// (b) Operand, instruction, constant, global and table fetches without bounds checks.
    Fetch,
    /// (c) Program counter and register file held as raw pointers across instructions.
    Ptrs,
    /// (d) Value tag and payload decoded without checked conversions.
    Value,
    /// (e) Object slot reads and writes through the heap handle without bounds checks.
    Object,
    /// (a)..(e) together.
    All,
}

impl Core {
    pub const ALL_MODES: [Self; 7] = [
        Self::Safe,
        Self::Regs,
        Self::Fetch,
        Self::Ptrs,
        Self::Value,
        Self::Object,
        Self::All,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "safe" => Some(Self::Safe),
            "regs" | "a" => Some(Self::Regs),
            "fetch" | "b" => Some(Self::Fetch),
            "ptrs" | "c" => Some(Self::Ptrs),
            "value" | "d" => Some(Self::Value),
            "object" | "e" => Some(Self::Object),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

pub(crate) fn dispatch_all(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<true, true, true, true, true>(realm, boundary, host)
}

fn dispatch_safe(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    realm.dispatch_safe(boundary, host)
}

fn dispatch_regs(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<true, false, false, false, false>(realm, boundary, host)
}

fn dispatch_fetch(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<false, true, false, false, false>(realm, boundary, host)
}

fn dispatch_ptrs(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<false, false, true, false, false>(realm, boundary, host)
}

fn dispatch_value(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<false, false, false, true, false>(realm, boundary, host)
}

fn dispatch_object(realm: &mut Realm, boundary: usize, host: &mut dyn Host) -> Run<V> {
    dispatch::run::<false, false, false, false, true>(realm, boundary, host)
}

pub(crate) fn dispatch_for(core: Core) -> fn(&mut Realm, usize, &mut dyn Host) -> Run<V> {
    match core {
        Core::Safe => dispatch_safe,
        Core::Regs => dispatch_regs,
        Core::Fetch => dispatch_fetch,
        Core::Ptrs => dispatch_ptrs,
        Core::Value => dispatch_value,
        Core::Object => dispatch_object,
        Core::All => dispatch_all,
    }
}

#[cfg(test)]
mod tests {
    use super::{ops, Core};
    use crate::{HandleKind, JsValue as V};

    #[test]
    fn small_page_store_detaches_before_overwriting_shared_bytes() {
        use crate::heap::{Heap, Payload};
        let mut heap = Heap::new(1 << 20);
        let object = heap
            .put(
                HandleKind::Object,
                Payload::Words(&[V::number(0.0), V::int(7)]),
                None,
            )
            .unwrap();
        let id = object.handle_id(HandleKind::Object).unwrap();
        let original = heap.clone();
        for value in [V::int(11), V::int(13)] {
            ops::object_word_write_unchecked(&mut heap, id, 1, value);
            assert_eq!(heap.words(object).unwrap().nth(1), Some(value));
            assert_eq!(original.words(object).unwrap().nth(1), Some(V::int(7)));
        }
    }

    #[test]
    fn numeric_operands_preserve_binary64_bits_and_exclude_handles() {
        let check = |v: V| {
            let expected = v.as_number().map(f64::to_bits);
            assert_eq!(
                super::dispatch::as_number::<true>(v).map(f64::to_bits),
                expected
            );
        };
        for exponent in 0..=0x7ffu64 {
            for sign in [0, 1 << 63] {
                for mantissa in [0, 1, (1 << 52) - 1] {
                    check(V::number(f64::from_bits(sign | exponent << 52 | mantissa)));
                }
            }
        }
        for i in [i32::MIN, -1, 0, 1, i32::MAX] {
            check(V::int(i));
        }
        for other in [
            V::UNDEFINED,
            V::NULL,
            V::HOLE,
            V::bool(false),
            V::bool(true),
            V::core_method(1),
        ] {
            check(other);
        }
        for kind in (0..=u8::MAX).filter_map(HandleKind::decode) {
            check(V::handle(kind, u32::MAX));
        }
    }

    #[test]
    fn equality_of_each_pair_of_kinds_matches_the_reference() {
        let mut values = vec![
            V::UNDEFINED,
            V::NULL,
            V::HOLE,
            V::bool(false),
            V::bool(true),
            V::int(0),
            V::int(1),
            V::int(i32::MIN),
            V::number(0.0),
            V::number(-0.0),
            V::number(1.0),
            V::number(0.5),
            V::number(f64::NAN),
            V::number(f64::INFINITY),
            V::core_method(0),
            V::typed_method(1),
            V::intl_method(3),
        ];
        for kind in (0..=u8::MAX).filter_map(HandleKind::decode) {
            values.extend([V::handle(kind, 0), V::handle(kind, 1)]);
        }
        for &left in &values {
            for &right in &values {
                assert_eq!(
                    super::dispatch::strictly_equal::<true>(left, right),
                    crate::dispatch::strictly_equal(left, right)
                );
            }
        }
    }

    #[test]
    fn raw_value_decode_matches_safe_for_every_tag_and_handle_kind() {
        let cases = [
            V::UNDEFINED,
            V::NULL,
            V::bool(false),
            V::bool(true),
            V::int(0),
            V::int(-1),
            V::int(i32::MIN),
            V::int(i32::MAX),
            V::number(0.0),
            V::number(-0.0),
            V::number(3.5),
            V::number(-1e300),
            V::number(f64::INFINITY),
            V::number(f64::NEG_INFINITY),
            V::number(f64::NAN),
            V::core_method(0),
            V::typed_method(7),
            V::intl_method(3),
            V::HOLE,
        ];
        for v in cases {
            match ops::decode_value(v) {
                ops::RawValue::Number(n) => {
                    let s = v.as_number().expect("safe number");
                    assert_eq!(n.to_bits(), s.to_bits());
                }
                ops::RawValue::Bool(b) => assert_eq!(v.as_bool(), Some(b)),
                ops::RawValue::Undefined => assert_eq!(v, V::UNDEFINED),
                ops::RawValue::Null => assert_eq!(v, V::NULL),
                ops::RawValue::Hole => assert_eq!(v, V::HOLE),
                ops::RawValue::Native(id) => {
                    assert!(
                        v.core_id().is_some() || v.typed_id().is_some() || v.intl_id().is_some()
                    );
                    assert_eq!(id, v.bits() as u32);
                }
                ops::RawValue::Handle(..) => panic!("unexpected handle"),
            }
        }
        for n in 0u8..=255 {
            if let Some(kind) = HandleKind::decode(n) {
                let h = V::handle(kind, 0x1234_5678);
                match ops::decode_value(h) {
                    ops::RawValue::Handle(k, id) => {
                        assert_eq!(k, kind);
                        assert_eq!(id, 0x1234_5678);
                    }
                    _ => panic!("expected handle for kind {n}"),
                }
            } else {
                assert!(n >= 35);
            }
        }
        assert_eq!(Core::ALL_MODES.len(), 7);
    }
}
