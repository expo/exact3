//! Each encoding of the value word against the answers of the word as it
//! has been (LLP 1189 §12.4): its bits, equality, `typeof`, truthiness and
//! number conversion. `present` is those answers, written over the 64 bits
//! and frozen here; a record's words and an image's bytes are these bits.
use super::{packed, typed, HandleKind};
use crate::{dispatch, Realm, V};
use exact_js_vm_api::JsRealm as _;

mod present {
    pub const KINDS: u8 = 35;
    pub fn as_number(bits: u64) -> Option<u64> {
        if bits >> 32 == 0x7ffc_0000 {
            return Some((bits as i32 as f64).to_bits());
        }
        let n = f64::from_bits(bits);
        (!n.is_nan() || bits == 0x7ff8_0000_0000_0000).then_some(bits)
    }
    pub fn as_bool(bits: u64) -> Option<bool> {
        (bits | 1 == 0x7ffb_0000_0000_0001).then_some(bits & 1 == 1)
    }
    pub fn reference(bits: u64) -> Option<(u8, u32)> {
        let kind = (bits >> 32) as u8;
        (bits >> 40 == 0x7ffd00 && kind < KINDS).then_some((kind, bits as u32))
    }
    /// The identity of a built-in in the range of 65,536 from `base`.
    pub fn identity(bits: u64, base: u64) -> Option<u16> {
        bits.checked_sub(0x7ffe_0000_0000_0000 + base)?
            .try_into()
            .ok()
    }
    /// Kinds 2, 20 and 32 are strings, symbols and BigInts.
    pub fn primitive(kind: u8) -> bool {
        matches!(kind, 2 | 20 | 32)
    }
    pub fn type_name(bits: u64, core: bool) -> Option<&'static str> {
        Some(if core || identity(bits, 0x10000).is_some() {
            "function"
        } else if as_bool(bits).is_some() {
            "boolean"
        } else if as_number(bits).is_some() {
            "number"
        } else if bits == 0x7ff9_0000_0000_0000 {
            "undefined"
        } else {
            match reference(bits) {
                Some((2, _)) => "string",
                Some((32, _)) => "bigint",
                Some((31, _)) => return None,
                Some((3 | 17 | 16 | 22 | 23, _)) => "function",
                Some((20, _)) => "symbol",
                _ => "object",
            }
        })
    }
    /// A value's truth when no record need be read.
    pub fn truthy(bits: u64) -> Option<bool> {
        if let Some(test) = as_bool(bits) {
            return Some(test);
        }
        if let Some(n) = as_number(bits) {
            let n = f64::from_bits(n);
            return Some(n != 0. && !n.is_nan());
        }
        if matches!(reference(bits), Some((2 | 32, _))) {
            return None;
        }
        Some(bits != 0x7ffa_0000_0000_0000 && bits != 0x7ff9_0000_0000_0000)
    }
}

/// Words of every head: doubles of each sign and class, every tag, every
/// kind byte a handle could hold and some it could not, over payloads at
/// the edges of an integer and of each built-in range.
fn samples() -> Vec<u64> {
    let heads = [
        0x0000u64, 0x0001, 0x3ff0, 0x4000, 0x7fef, 0x7ff0, 0x7ff1, 0x7ff7, 0x7ff8, 0x7ff9, 0x7ffa,
        0x7ffb, 0x7ffc, 0x7ffd, 0x7ffe, 0x7fff, 0x8000, 0xbff0, 0xfff0, 0xfff8, 0xfffc, 0xffff,
    ];
    let payloads = [
        0u64,
        1,
        2,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_ffff,
        0xffff,
        0x10000,
        0x1ffff,
        0x20000,
        0x2ffff,
        0x30000,
    ];
    let mut all = vec![];
    for head in heads {
        for upper in [0u64, 1, 0xff] {
            for kind in (0..=u64::from(present::KINDS) + 1).chain([0xff]) {
                for payload in payloads {
                    all.push(head << 48 | upper << 40 | kind << 32 | payload);
                }
            }
        }
    }
    all
}

/// Holds `$encoding`'s word to the present answers over the samples.
macro_rules! agrees {
    ($encoding:ident) => {{
        use $encoding::JsValue as W;
        assert_eq!(std::mem::size_of::<W>(), 8);
        assert_eq!(W::UNDEFINED.bits(), 0x7ff9_0000_0000_0000);
        assert_eq!(W::NULL.bits(), 0x7ffa_0000_0000_0000);
        assert_eq!(W::HOLE.bits(), 0x7fff_0000_0000_0000);
        for b in [false, true] {
            assert_eq!(W::bool(b).bits(), 0x7ffb_0000_0000_0000 | u64::from(b));
        }
        for n in [0, 1, -1, i32::MAX, i32::MIN, 65_536] {
            assert_eq!(
                W::int(n).bits(),
                0x7ffc_0000_0000_0000 | u64::from(n as u32)
            );
        }
        for n in [
            0.,
            -0.,
            1.5,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN_POSITIVE,
            4294967296.5,
        ] {
            assert_eq!(W::number(n).bits(), n.to_bits());
        }
        for nan in [f64::NAN, -f64::NAN, f64::from_bits(0x7ff8_0000_0000_0001)] {
            assert_eq!(W::number(nan).bits(), 0x7ff8_0000_0000_0000);
        }
        for id in [0u16, 1, 0x7fff, 0xffff] {
            let native = 0x7ffe_0000_0000_0000 + u64::from(id);
            assert_eq!(W::core_method(id).bits(), native);
            assert_eq!(W::typed_method(id).bits(), native + 0x10000);
            assert_eq!(W::intl_method(id).bits(), native + 0x20000);
        }
        for kind in 0..present::KINDS {
            let k = HandleKind::decode(kind).unwrap();
            for id in [0u32, 1, u32::MAX] {
                let bits = 0x7ffd_0000_0000_0000 | u64::from(kind) << 32 | u64::from(id);
                assert_eq!(W::handle(k, id).bits(), bits);
            }
        }
        assert!(HandleKind::decode(present::KINDS).is_none());
        let samples = samples();
        for &bits in &samples {
            let w = W::word(bits);
            assert_eq!(w.bits(), bits);
            assert_eq!(
                w.as_number().map(f64::to_bits),
                present::as_number(bits),
                "{bits:#x}"
            );
            assert_eq!(w.as_bool(), present::as_bool(bits), "{bits:#x}");
            let reference = present::reference(bits);
            assert_eq!(
                w.reference().map(|(k, id)| (k as u8, id)),
                reference,
                "{bits:#x}"
            );
            for kind in 0..present::KINDS {
                let k = HandleKind::decode(kind).unwrap();
                let id = reference.filter(|r| r.0 == kind).map(|r| r.1);
                assert_eq!(w.handle_id(k), id, "{bits:#x} as {k:?}");
            }
            assert_eq!(w.core_id(), present::identity(bits, 0), "{bits:#x}");
            assert_eq!(w.typed_id(), present::identity(bits, 0x10000), "{bits:#x}");
            assert_eq!(w.intl_id(), present::identity(bits, 0x20000), "{bits:#x}");
            let object = w.native().is_some()
                || present::identity(bits, 0x10000).is_some()
                || reference.is_some_and(|(kind, _)| !present::primitive(kind));
            assert_eq!(w.is_object(), object, "{bits:#x}");
        }
        // Two words are equal where their bits are.
        for (i, &x) in samples.iter().enumerate().step_by(97) {
            for &y in samples.iter().skip(i % 89).step_by(89).chain([&x]) {
                assert_eq!(W::word(x) == W::word(y), x == y, "{x:#x} {y:#x}");
            }
        }
    }};
}

#[test]
fn the_packed_word_answers_as_the_word_has() {
    agrees!(packed);
}

#[test]
fn the_typed_word_answers_as_the_word_has() {
    agrees!(typed);
}

/// The engine's own questions of the word it runs on: `typeof`, truth
/// where no record is read, and the number a value converts to where none
/// is.
#[test]
fn the_engine_reads_the_word_as_it_has() {
    let realm = Realm::new(Default::default(), Default::default());
    for bits in samples() {
        let v = V::word(bits);
        let core = v.native().is_some();
        assert_eq!(
            dispatch::type_name(v),
            present::type_name(bits, core),
            "{bits:#x}"
        );
        assert_eq!(dispatch::truthy(v), present::truthy(bits), "{bits:#x}");
        if present::reference(bits).is_some() {
            continue;
        }
        if let Some(truth) = present::truthy(bits) {
            assert_eq!(realm.builtin_truthy(v), truth, "{bits:#x}");
        }
        let number = match (present::as_number(bits), present::as_bool(bits)) {
            (Some(n), _) => f64::from_bits(n),
            (_, Some(b)) => f64::from(u8::from(b)),
            _ if bits == 0x7ffa_0000_0000_0000 => 0.,
            _ => continue,
        };
        assert_eq!(realm.numeric(v).to_bits(), number.to_bits(), "{bits:#x}");
    }
}
