#![forbid(unsafe_code)]
//! Fixed-width views share a realm-owned byte buffer.
use exact_js_vm::{
    BufferView, BuiltinResult as R, HandleKind as K, JsValue as V, Realm, TypedArrayProvider,
    TypedMember,
};
use exact_js_vm_api::{Failure, Host};
use std::ops::Range;
pub struct TypedArrays;
const TYPES: [&[u8]; 11] = [
    b"ArrayBuffer",
    b"DataView",
    b"Int8Array",
    b"Uint8Array",
    b"Int16Array",
    b"Uint16Array",
    b"Int32Array",
    b"Uint32Array",
    b"Float32Array",
    b"Float64Array",
    b"Uint8ClampedArray",
];
const WIDTH: [usize; 11] = [1, 1, 1, 1, 2, 2, 4, 4, 4, 8, 1];
const CLAMPED: u8 = 10;
const BASE: u16 = 16;
const METHODS: [TypedMember; 14] = [
    TypedMember {
        name: b"slice",
        id: BASE + 0,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"subarray",
        id: BASE + 1,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"fill",
        id: BASE + 2,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"set",
        id: BASE + 3,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"getUint8",
        id: BASE + 4,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"setUint8",
        id: BASE + 5,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"getInt32",
        id: BASE + 6,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"setInt32",
        id: BASE + 7,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"getUint32",
        id: BASE + 8,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"setUint32",
        id: BASE + 9,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"getFloat32",
        id: BASE + 10,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"setFloat32",
        id: BASE + 11,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"getFloat64",
        id: BASE + 12,
        length: 1,
        getter: false,
    },
    TypedMember {
        name: b"setFloat64",
        id: BASE + 13,
        length: 2,
        getter: false,
    },
];

const ARRAY_BUFFER: &[TypedMember] = &[
    TypedMember {
        name: b"slice",
        id: BASE + 14,
        length: 2,
        getter: false,
    },
    TypedMember {
        name: b"byteLength",
        id: BASE + 15,
        length: 0,
        getter: true,
    },
];
const TYPED_ARRAY: &[TypedMember] = &[
    METHODS[0],
    METHODS[1],
    METHODS[2],
    METHODS[3],
    TypedMember {
        name: b"length",
        id: BASE + 16,
        length: 0,
        getter: true,
    },
    TypedMember {
        name: b"byteLength",
        id: BASE + 17,
        length: 0,
        getter: true,
    },
    TypedMember {
        name: b"byteOffset",
        id: BASE + 18,
        length: 0,
        getter: true,
    },
    TypedMember {
        name: b"buffer",
        id: BASE + 19,
        length: 0,
        getter: true,
    },
];
const DATA_VIEW: &[TypedMember] = &[
    METHODS[4],
    METHODS[5],
    METHODS[6],
    METHODS[7],
    METHODS[8],
    METHODS[9],
    METHODS[10],
    METHODS[11],
    METHODS[12],
    METHODS[13],
    TypedMember {
        name: b"byteLength",
        id: BASE + 20,
        length: 0,
        getter: true,
    },
    TypedMember {
        name: b"byteOffset",
        id: BASE + 21,
        length: 0,
        getter: true,
    },
    TypedMember {
        name: b"buffer",
        id: BASE + 22,
        length: 0,
        getter: true,
    },
];
fn range() -> Failure {
    Failure::Thrown("RangeError".into())
}
fn ty() -> Failure {
    Failure::Thrown("TypeError".into())
}
fn index(n: f64) -> R<usize> {
    let n = n.trunc();
    if n.is_nan() {
        return Ok(0);
    }
    if n < 0. || n > u32::MAX as f64 {
        return Err(range());
    }
    Ok(n as usize)
}
fn relative(
    r: &mut Realm,
    arg: Option<&V>,
    len: usize,
    default: usize,
    host: &mut dyn Host,
) -> R<usize> {
    let Some(&v) = arg.filter(|&&v| v != V::UNDEFINED) else {
        return Ok(default);
    };
    let n = r.builtin_number(v, host)?.trunc();
    Ok(if n < 0. {
        (len as f64 + n).max(0.) as usize
    } else {
        (n as usize).min(len)
    })
}
fn kind(v: V) -> Option<K> {
    v.reference().map(|(k, _)| k)
}
fn width(kind: u8) -> R<usize> {
    WIDTH.get(usize::from(kind)).copied().ok_or_else(ty)
}
fn offset(view: BufferView, i: usize, width: usize) -> R<usize> {
    i.checked_mul(width)
        .and_then(|n| n.checked_add(view.offset as usize))
        .ok_or_else(range)
}
fn byte_range(start: usize, size: usize) -> R<Range<usize>> {
    Ok(start..start.checked_add(size).ok_or_else(range)?)
}
const NAN32: f32 = f32::from_bits(0x7fc0_0000);
const NAN64: f64 = f64::from_bits(0x7ff8_0000_0000_0000);

fn decode(kind: u8, bytes: &[u8], little: bool) -> R<f64> {
    let width = width(kind)?;
    let mut raw = [0; 8];
    raw[..width].copy_from_slice(bytes.get(..width).ok_or_else(range)?);
    if !little {
        raw[..width].reverse()
    }
    let u = u64::from_le_bytes(raw);
    Ok(match kind {
        2 => u as i8 as f64,
        3 | CLAMPED => u as u8 as f64,
        4 => u as i16 as f64,
        5 => u as u16 as f64,
        6 => u as i32 as f64,
        7 => u as u32 as f64,
        8 => {
            let n = f32::from_bits(u as u32);
            if n.is_nan() {
                NAN64
            } else {
                f64::from(n)
            }
        }
        9 => {
            let n = f64::from_bits(u);
            if n.is_nan() {
                NAN64
            } else {
                n
            }
        }
        _ => return Err(ty()),
    })
}
fn encode(kind: u8, n: f64, bytes: &mut [u8], little: bool) -> R<()> {
    let width = width(kind)?;
    let bits = match kind {
        2..=7 => (n.trunc() % 4294967296.) as i64 as u64,
        8 => u64::from(if n.is_nan() { NAN32 } else { n as f32 }.to_bits()),
        9 => if n.is_nan() { NAN64 } else { n }.to_bits(),
        CLAMPED => n.clamp(0., 255.).round_ties_even() as u64,
        _ => return Err(ty()),
    };
    let out = bytes.get_mut(..width).ok_or_else(range)?;
    out.copy_from_slice(&bits.to_le_bytes()[..width]);
    if !little {
        out.reverse()
    }
    Ok(())
}
impl TypedArrays {
    fn construct(&self, r: &mut Realm, k: u8, args: &[V], host: &mut dyn Host) -> R<V> {
        let arg = args.first().copied().unwrap_or(V::UNDEFINED);
        let width = width(k)?;
        if k == 0 {
            let length = index(r.builtin_number(arg, host)?)?;
            return r.allocate_buffer(length);
        }
        let (buf, off, len) = if kind(arg) == Some(K::ArrayBuffer) {
            let total = r.buffer_bytes(arg)?.len();
            let off = index(r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?)?;
            let left = total.checked_sub(off).ok_or_else(range)?;
            if off % width != 0 {
                return Err(range());
            }
            let len = if let Some(v) = args.get(2).filter(|&&v| v != V::UNDEFINED) {
                index(r.builtin_number(*v, host)?)?
            } else {
                if left % width != 0 {
                    return Err(range());
                }
                left / width
            };
            if len > u32::MAX as usize || len > left / width {
                return Err(range());
            }
            (arg, off, len)
        } else {
            if k == 1 {
                return Err(ty());
            }
            let len = match kind(arg) {
                Some(K::Array) => r.array_length(arg)?,
                Some(K::TypedArray) => {
                    let view = r.view(arg)?;
                    r.buffer_bytes(view.buffer)?;
                    view.length as usize
                }
                _ => index(r.builtin_number(arg, host)?)?,
            };
            let size = len
                .checked_mul(width)
                .filter(|&n| n <= u32::MAX as usize)
                .ok_or_else(range)?;
            let buf = r.allocate_buffer(size)?;
            (buf, 0, len)
        };
        r.builtin_root(buf)?;
        let view = r.allocate_view(BufferView {
            buffer: buf,
            kind: k,
            offset: off as u32,
            length: len as u32,
        })?;
        if matches!(kind(arg), Some(K::Array | K::TypedArray)) {
            r.builtin_root(view)?;
            self.copy(r, view, arg, 0, host)?;
        }
        Ok(view)
    }
    fn copy_bytes(
        &self,
        r: &mut Realm,
        src: V,
        from: usize,
        dst: V,
        to: usize,
        len: usize,
        width: usize,
    ) -> R<()> {
        let size = len.checked_mul(width).ok_or_else(range)?;
        r.buffer_bytes(src)?
            .get(byte_range(from, size)?)
            .ok_or_else(range)?;
        r.buffer_bytes(dst)?
            .get(byte_range(to, size)?)
            .ok_or_else(range)?;
        let backwards = src == dst && to > from;
        for copied in (0..len).step_by(4096) {
            let count = (len - copied).min(4096);
            r.builtin_spend(count)?;
            let offset = if backwards {
                len - copied - count
            } else {
                copied
            } * width;
            let from = from + offset;
            let to = to + offset;
            let bytes = count * width;
            if src == dst {
                r.writable_buffer(dst)?.copy_within(from..from + bytes, to)
            } else {
                r.builtin_reserve(bytes)?;
                let chunk = r
                    .buffer_bytes(src)?
                    .get(from..from + bytes)
                    .ok_or_else(range)?
                    .to_vec();
                r.writable_buffer(dst)?
                    .get_mut(to..to + bytes)
                    .ok_or_else(range)?
                    .copy_from_slice(&chunk)
            }
        }
        Ok(())
    }
    fn copy(&self, r: &mut Realm, dst: V, src: V, start: usize, host: &mut dyn Host) -> R<()> {
        let dest = r.view(dst)?;
        r.buffer_bytes(dest.buffer)?;
        let source = if kind(src) == Some(K::TypedArray) {
            Some(r.view(src)?)
        } else {
            None
        };
        let len = if let Some(v) = source {
            r.buffer_bytes(v.buffer)?;
            v.length as usize
        } else {
            r.array_length(src)?
        };
        if len
            > (dest.length as usize)
                .checked_sub(start)
                .ok_or_else(range)?
        {
            return Err(range());
        }
        if let Some(v) = source.filter(|v| v.kind == dest.kind) {
            let width = width(v.kind)?;
            let from = v.offset as usize;
            let to = offset(dest, start, width)?;
            self.copy_bytes(r, v.buffer, from, dest.buffer, to, len, width)?;
            return Ok(());
        }
        r.builtin_reserve(len.checked_mul(8).ok_or_else(range)?)?;
        let mut vals = Vec::with_capacity(len);
        for i in 0..len {
            r.builtin_spend(1)?;
            let value = if source.is_some() {
                self.read(r, src, i)?.ok_or_else(ty)?
            } else {
                let value = r.array_element(src, i)?;
                r.builtin_root(value)?;
                value
            };
            vals.push(value);
        }
        for (i, v) in vals.into_iter().enumerate() {
            r.builtin_spend(1)?;
            self.write(r, dst, start + i, v, host)?
        }
        Ok(())
    }
}
impl TypedArrayProvider for TypedArrays {
    fn constructor_name(&self, id: u16) -> Option<&'static [u8]> {
        TYPES.get(usize::from(id)).copied()
    }
    fn prototype_members(&self, id: u16) -> &'static [TypedMember] {
        match id {
            0 => ARRAY_BUFFER,
            1 => DATA_VIEW,
            _ => TYPED_ARRAY,
        }
    }
    fn get_f64(&self, r: &mut Realm, view: V, index: V, host: &mut dyn Host) -> R<V> {
        self.call(r, BASE + 12, view, &[index, V::bool(true)], host)
    }
    fn is_constructor(&self, id: u16) -> bool {
        usize::from(id) < TYPES.len()
    }
    fn global(&self, name: &[u8]) -> Option<u16> {
        TYPES.iter().position(|n| *n == name).map(|i| i as u16)
    }
    fn valid(&self, v: BufferView, bytes: usize, detached: bool) -> bool {
        let Ok(w) = width(v.kind) else {
            return false;
        };
        v.kind != 0
            && (v.offset as usize).is_multiple_of(w)
            && (detached || offset(v, v.length as usize, w).is_ok_and(|end| end <= bytes))
    }
    fn property(&self, r: &Realm, receiver: V, name: &[u8]) -> R<Option<V>> {
        if kind(receiver) == Some(K::ArrayBuffer) {
            return Ok(match name {
                b"byteLength" => Some(V::number(
                    r.buffer_bytes(receiver).map_or(0, <[u8]>::len) as f64
                )),
                _ => None,
            });
        }
        let v = r.view(receiver)?;
        let live = r.buffer_bytes(v.buffer).is_ok();
        if v.kind == 1 && !live && matches!(name, b"byteLength" | b"byteOffset") {
            return Err(ty());
        }
        Ok(match name {
            b"length" if v.kind != 1 => Some(V::number(if live { v.length } else { 0 } as f64)),
            b"byteLength" => Some(V::number(if live {
                v.length as f64 * width(v.kind)? as f64
            } else {
                0.
            })),
            b"byteOffset" => Some(V::number(if live { v.offset } else { 0 } as f64)),
            b"buffer" => Some(v.buffer),
            _ => None,
        })
    }
    fn read(&self, r: &Realm, view: V, i: usize) -> R<Option<V>> {
        let (v, bytes) = r.view_bytes(view)?;
        if i >= v.length as usize || v.kind == 1 {
            return Ok(None);
        }
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        if v.kind == 3 {
            let byte = *bytes.get(v.offset as usize + i).ok_or_else(range)?;
            return Ok(Some(V::number(f64::from(byte))));
        }
        let width = width(v.kind)?;
        let part = byte_range(offset(v, i, width)?, width)?;
        Ok(Some(V::number(decode(
            v.kind,
            bytes.get(part).ok_or_else(range)?,
            true,
        )?)))
    }
    fn uint8_elements<'a>(&self, r: &'a Realm, view: V) -> Option<&'a [u8]> {
        let (v, bytes) = r.view_bytes(view).ok()?;
        if v.kind != 3 {
            return None;
        }
        let start = v.offset as usize;
        bytes?.get(start..start + v.length as usize)
    }
    fn write(&self, r: &mut Realm, view: V, i: usize, value: V, host: &mut dyn Host) -> R<()> {
        let n = r.builtin_number(value, host)?;
        let v = r.view(view)?;
        if i >= v.length as usize || v.kind == 1 || r.buffer_bytes(v.buffer).is_err() {
            return Ok(());
        }
        let width = width(v.kind)?;
        let part = byte_range(offset(v, i, width)?, width)?;
        let out = r
            .writable_buffer(v.buffer)?
            .get_mut(part)
            .ok_or_else(range)?;
        encode(v.kind, n, out, true)
    }
    fn call(&self, r: &mut Realm, id: u16, recv: V, args: &[V], host: &mut dyn Host) -> R<V> {
        if id < TYPES.len() as u16 {
            return self.construct(r, id as u8, args, host);
        }
        let method = id.checked_sub(BASE).ok_or_else(ty)?;
        if method == 14 {
            let len = r.buffer_bytes(recv)?.len();
            let a = relative(r, args.first(), len, 0, host)?;
            let b = relative(r, args.get(1), len, len, host)?.max(a);
            let out = r.allocate_buffer(b - a)?;
            r.builtin_root(out)?;
            self.copy_bytes(r, recv, a, out, 0, b - a, 1)?;
            return Ok(out);
        }
        if method >= 15 {
            let name = match method {
                15 if kind(recv) == Some(K::ArrayBuffer) => b"byteLength".as_slice(),
                16..=19 if kind(recv) == Some(K::TypedArray) && r.view(recv)?.kind != 1 => {
                    TYPED_ARRAY[usize::from(method - 12)].name
                }
                20..=22 if kind(recv) == Some(K::TypedArray) && r.view(recv)?.kind == 1 => {
                    DATA_VIEW[usize::from(method - 10)].name
                }
                _ => return Err(ty()),
            };
            return self.property(r, recv, name)?.ok_or_else(ty);
        }
        let v = r.view(recv)?;
        r.buffer_bytes(v.buffer)?;
        let len = v.length as usize;
        if method < 4 && v.kind == 1 {
            return Err(ty());
        }
        match method {
            0 | 1 => {
                let a = relative(r, args.first(), len, 0, host)?;
                let b = relative(r, args.get(1), len, len, host)?.max(a);
                let sub = r.allocate_view(BufferView {
                    offset: offset(v, a, width(v.kind)?)?
                        .try_into()
                        .map_err(|_| range())?,
                    length: (b - a) as u32,
                    ..v
                })?;
                if method == 1 {
                    return Ok(sub);
                }
                r.builtin_root(sub)?;
                self.construct(r, v.kind, &[sub], host)
            }
            2 => {
                let width = width(v.kind)?;
                let n = r.builtin_number(args.first().copied().unwrap_or(V::UNDEFINED), host)?;
                let a = relative(r, args.get(1), len, 0, host)?;
                let b = relative(r, args.get(2), len, len, host)?.max(a);
                for start in (a..b).step_by(4096) {
                    let end = start.saturating_add(4096).min(b);
                    r.builtin_spend(end - start)?;
                    let part = offset(v, start, width)?..offset(v, end, width)?;
                    let out = r
                        .writable_buffer(v.buffer)?
                        .get_mut(part)
                        .ok_or_else(range)?;
                    for elem in out.chunks_exact_mut(width) {
                        encode(v.kind, n, elem, true)?
                    }
                }
                Ok(recv)
            }
            3 => {
                let off =
                    index(r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?)?;
                self.copy(r, recv, *args.first().ok_or_else(ty)?, off, host)?;
                Ok(V::UNDEFINED)
            }
            4..=13 if v.kind == 1 => {
                let k = [3, 6, 7, 8, 9][((method - 4) / 2) as usize];
                let set = method % 2 == 1;
                let i =
                    index(r.builtin_number(args.first().copied().unwrap_or(V::UNDEFINED), host)?)?;
                let width = width(k)?;
                if byte_range(i, width)?.end > len {
                    return Err(range());
                }
                let part = byte_range(offset(v, i, 1)?, width)?;
                let le = args
                    .get(if set { 2 } else { 1 })
                    .is_some_and(|&v| r.builtin_truthy(v));
                if set {
                    let n = r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?;
                    let out = r
                        .writable_buffer(v.buffer)?
                        .get_mut(part)
                        .ok_or_else(range)?;
                    encode(k, n, out, le)?;
                    Ok(V::UNDEFINED)
                } else {
                    let bytes = r.buffer_bytes(v.buffer)?.get(part).ok_or_else(range)?;
                    Ok(V::number(decode(k, bytes, le)?))
                }
            }
            _ => Err(ty()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_js_vm_api::{HostArg, RequestId};

    struct NoHost;
    impl Host for NoHost {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            panic!("unexpected host request");
        }
    }

    #[test]
    fn seeded_float_nan_payloads_are_canonical_in_both_byte_orders() {
        let input = f64::from_bits(0xfff0_0000_0000_0042);
        for (kind, raw, canonical, width) in [
            (8, 0xff80_0042u64, 0x7fc0_0000u64, 4),
            (9, 0xfff0_0000_0000_0042, 0x7ff8_0000_0000_0000, 8),
        ] {
            for little in [true, false] {
                let bytes = |bits: u64| {
                    let mut bytes = bits.to_le_bytes()[..width].to_vec();
                    if !little {
                        bytes.reverse();
                    }
                    bytes
                };
                let mut out = [0; 8];
                encode(kind, input, &mut out, little).unwrap();
                assert_eq!(&out[..width], bytes(canonical));
                assert_eq!(
                    decode(kind, &bytes(raw), little).unwrap().to_bits(),
                    NAN64.to_bits()
                );
                encode(kind, -0., &mut out, little).unwrap();
                assert_eq!(
                    decode(kind, &out, little).unwrap().to_bits(),
                    (-0.0f64).to_bits()
                );
            }
        }
    }

    #[test]
    fn seeded_view_kind_and_end_bounds_are_checked() {
        let mut r = Realm::with_builtins(Default::default(), Default::default(), &TypedArrays);
        let buffer = r.allocate_buffer(16).unwrap();
        let view = BufferView {
            buffer,
            kind: 1,
            offset: 8,
            length: 8,
        };
        let data = r.allocate_view(view).unwrap();
        let get_f64 = BASE + 12;
        for index in [1., u32::MAX as f64] {
            assert_eq!(
                TypedArrays.call(&mut r, get_f64, data, &[V::number(index)], &mut NoHost),
                Err(range())
            );
        }
        assert_eq!(
            TypedArrays.call(&mut r, get_f64, data, &[V::int(0)], &mut NoHost),
            Ok(V::number(0.))
        );
        assert!(r
            .allocate_view(BufferView {
                kind: u8::MAX,
                ..view
            })
            .is_err());
        assert!(r
            .allocate_view(BufferView {
                kind: 9,
                length: u32::MAX,
                ..view
            })
            .is_err());
        assert_eq!(decode(u8::MAX, &[], true), Err(ty()));
        assert_eq!(encode(u8::MAX, 0., &mut [], true), Err(ty()));
    }
}

#[cfg(test)]
mod hot_path_tests;
