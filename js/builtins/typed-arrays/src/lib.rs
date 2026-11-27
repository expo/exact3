#![forbid(unsafe_code)]
//! Fixed-width views share a realm-owned byte buffer.
use exact_js_vm::{
    BufferBounds, BufferView, BuiltinResult as R, HandleKind as K, JsValue as V, Realm,
    TypedArrayMethod, TypedArrayProvider, TypedMember, SHARED_BUFFER_ID,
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
const FLOAT16: u8 = 14;
use exact_js_builtins_core::binary16;

const fn member(name: &'static [u8], id: u16, length: i32, getter: bool) -> TypedMember {
    TypedMember {
        name,
        id: BASE + id,
        length,
        getter,
    }
}
const ARRAY_BUFFER: &[TypedMember] = &[
    member(b"slice", 14, 2, false),
    member(b"byteLength", 15, 0, true),
    member(b"resize", 23, 1, false),
    member(b"maxByteLength", 24, 0, true),
    member(b"resizable", 25, 0, true),
    member(b"detached", 26, 0, true),
    member(b"transfer", 27, 0, false),
    member(b"transferToFixedLength", 28, 0, false),
];
const BUFFER_IS_VIEW: u16 = 33;
const ARRAY_BUFFER_STATIC: &[TypedMember] = &[member(b"isView", BUFFER_IS_VIEW, 1, false)];
const SHARED_BUFFER: &[TypedMember] = &[
    member(b"grow", 29, 1, false),
    member(b"growable", 30, 0, true),
    member(b"maxByteLength", 31, 0, true),
    member(b"byteLength", 32, 0, true),
];
const TYPED_ARRAY_PREFIX: [TypedMember; 8] = [
    member(b"slice", 0, 2, false),
    member(b"subarray", 1, 2, false),
    member(b"fill", 2, 1, false),
    member(b"set", 3, 1, false),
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
macro_rules! typed_methods {
    ($($method:ident, $name:literal, $length:literal);* $(;)?) => {
        const EXTENSION: u16 = 64;
        const OPERATIONS: &[TypedArrayMethod] = &[$(TypedArrayMethod::$method),*];
        const TYPED_ARRAY: &[TypedMember] = &{
            let mut next = EXTENSION;
            let prefix = TYPED_ARRAY_PREFIX;
            let members = [
                prefix[0], prefix[1], prefix[2], prefix[3],
                prefix[4], prefix[5], prefix[6], prefix[7],
                $({
                    let id = next;
                    next += 1;
                    TypedMember { name: $name, id, length: $length, getter: false }
                }),*
            ];
            assert!(next as usize - EXTENSION as usize == OPERATIONS.len());
            members
        };
    }
}
typed_methods! {
    At, b"at", 1;
    CopyWithin, b"copyWithin", 2;
    Every, b"every", 1;
    Filter, b"filter", 1;
    Find, b"find", 1;
    FindIndex, b"findIndex", 1;
    FindLast, b"findLast", 1;
    FindLastIndex, b"findLastIndex", 1;
    ForEach, b"forEach", 1;
    Includes, b"includes", 1;
    IndexOf, b"indexOf", 1;
    Join, b"join", 1;
    LastIndexOf, b"lastIndexOf", 1;
    Map, b"map", 1;
    Reduce, b"reduce", 1;
    ReduceRight, b"reduceRight", 1;
    Reverse, b"reverse", 0;
    Some, b"some", 1;
    Sort, b"sort", 1;
    ToReversed, b"toReversed", 0;
    ToSorted, b"toSorted", 1;
    ToString, b"toString", 0;
    With, b"with", 2;
}

macro_rules! data_view_numbers {
    ($($kind:expr, $get:literal, $set:literal, $id:literal);* $(;)?) => {
        pub const DATA_VIEW: &[TypedMember] = &[
            member(b"byteLength", 20, 0, true),
            member(b"byteOffset", 21, 0, true),
            member(b"buffer", 22, 0, true),
            $(member($get, $id, 1, false), member($set, $id + 1, 2, false),)*
        ];
        fn data_view_number(method: u16) -> Option<(u8, bool)> {
            let kind = match method & !1 {
                $($id => $kind,)*
                _ => return None,
            };
            Some((kind, method & 1 == 1))
        }
    }
}
data_view_numbers! {
    3, b"getUint8", b"setUint8", 4;
    6, b"getInt32", b"setInt32", 6;
    7, b"getUint32", b"setUint32", 8;
    8, b"getFloat32", b"setFloat32", 10;
    9, b"getFloat64", b"setFloat64", 12;
    2, b"getInt8", b"setInt8", 34;
    4, b"getInt16", b"setInt16", 36;
    5, b"getUint16", b"setUint16", 38;
    FLOAT16, b"getFloat16", b"setFloat16", 40;
}

fn range() -> Failure {
    Failure::Thrown("RangeError".into())
}
fn ty() -> Failure {
    Failure::Thrown("TypeError".into())
}
pub fn index(n: f64) -> R<usize> {
    let n = n.trunc();
    if n.is_nan() {
        return Ok(0);
    }
    if n < 0. || n > u32::MAX as f64 {
        return Err(range());
    }
    Ok(n as usize)
}
pub fn relative(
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
    if kind == FLOAT16 {
        Ok(2)
    } else {
        WIDTH.get(usize::from(kind)).copied().ok_or_else(ty)
    }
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
        FLOAT16 => binary16::decode(u as u16),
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
        FLOAT16 => u64::from(binary16::encode(n)),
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
    pub fn extended_method(&self, id: u16) -> Option<TypedArrayMethod> {
        OPERATIONS
            .get(usize::from(id.checked_sub(EXTENSION)?))
            .copied()
    }

    pub fn view_property(&self, r: &Realm, receiver: V, name: &[u8], width: usize) -> R<Option<V>> {
        let (v, bytes) = r.view_bytes(receiver)?;
        let live = bytes.is_some();
        if v.kind == 1 && !live && matches!(name, b"byteLength" | b"byteOffset") {
            return Err(ty());
        }
        Ok(match name {
            b"length" if v.kind != 1 => Some(V::number(if live { v.length } else { 0 } as f64)),
            b"byteLength" => Some(V::number(if live {
                v.length as f64 * width as f64
            } else {
                0.
            })),
            b"byteOffset" => Some(V::number(if live { v.offset } else { 0 } as f64)),
            b"buffer" => Some(v.buffer),
            _ => None,
        })
    }

    fn construct_buffer(
        &self,
        r: &mut Realm,
        shared: bool,
        args: &[V],
        host: &mut dyn Host,
    ) -> R<V> {
        let length = index(r.builtin_number(args.first().copied().unwrap_or(V::UNDEFINED), host)?)?;
        let max = if let Some(&options) = args.get(1).filter(|x| x.is_object()) {
            let limit = r.builtin_named_value(options, b"maxByteLength", host)?;
            if limit == V::UNDEFINED {
                None
            } else {
                Some(index(r.builtin_number(limit, host)?)? as u32)
            }
        } else {
            None
        };
        r.allocate_bounded_buffer(length, BufferBounds { max, shared })
    }

    fn buffer_method(
        &self,
        r: &mut Realm,
        method: u16,
        receiver: V,
        args: &[V],
        host: &mut dyn Host,
    ) -> R<V> {
        let bounds = r.buffer_bounds(receiver)?;
        if bounds.shared != (method >= 29) {
            return Err(ty());
        }
        match method {
            23 | 29 => {
                if bounds.max.is_none() {
                    return Err(ty());
                }
                let size =
                    index(r.builtin_number(args.first().copied().unwrap_or(V::UNDEFINED), host)?)?;
                r.resize_buffer(receiver, size, bounds.shared)?;
                Ok(V::UNDEFINED)
            }
            24 | 31 => Ok(V::number(r.buffer_bytes(receiver).map_or(0, |bytes| {
                bounds.max.map_or(bytes.len(), |max| max as usize)
            }) as f64)),
            25 | 30 => Ok(V::bool(bounds.max.is_some())),
            26 => Ok(V::bool(r.buffer_bytes(receiver).is_err())),
            27 | 28 => {
                let size = match args.first().copied() {
                    Some(value) if value != V::UNDEFINED => index(r.builtin_number(value, host)?)?,
                    _ => r.buffer_bytes(receiver)?.len(),
                };
                let copy = r.buffer_bytes(receiver)?.len().min(size);
                let bounds = if method == 27 {
                    bounds
                } else {
                    BufferBounds::default()
                };
                let result = r.allocate_bounded_buffer(size, bounds)?;
                r.builtin_root(result)?;
                self.copy_bytes(r, receiver, 0, result, 0, copy, 1)?;
                r.detach_buffer(receiver)?;
                Ok(result)
            }
            32 => Ok(V::number(r.buffer_bytes(receiver)?.len() as f64)),
            _ => Err(ty()),
        }
    }

    fn construct(&self, r: &mut Realm, k: u8, args: &[V], host: &mut dyn Host) -> R<V> {
        let arg = args.first().copied().unwrap_or(V::UNDEFINED);
        if k == 0 || u16::from(k) == SHARED_BUFFER_ID {
            return self.construct_buffer(r, k != 0, args, host);
        }
        let width = width(k)?;
        let (buf, off, len, tracking, source) = if kind(arg) == Some(K::ArrayBuffer) {
            let off = index(r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?)?;
            if off % width != 0 {
                return Err(range());
            }
            let explicit = args
                .get(2)
                .copied()
                .filter(|&v| v != V::UNDEFINED)
                .map(|value| index(r.builtin_number(value, host)?))
                .transpose()?;
            let tracking = explicit.is_none() && r.buffer_bounds(arg)?.max.is_some();
            let left = r
                .buffer_bytes(arg)?
                .len()
                .checked_sub(off)
                .ok_or_else(range)?;
            if explicit.is_none() && !tracking && left % width != 0 {
                return Err(range());
            }
            let len = explicit.unwrap_or(left / width);
            if len > u32::MAX as usize || len > left / width {
                return Err(range());
            }
            (arg, off, len, tracking, None)
        } else {
            if k == 1 {
                return Err(ty());
            }
            let (source, len) = if arg.is_object() {
                let (source, len) = r.builtin_typed_array_source(arg, host)?;
                r.builtin_root(source)?;
                (Some(source), len)
            } else {
                (None, index(r.builtin_number(arg, host)?)?)
            };
            let size = len
                .checked_mul(width)
                .filter(|&n| n <= u32::MAX as usize)
                .ok_or_else(range)?;
            let buf = r.allocate_buffer(size)?;
            (buf, 0, len, false, source)
        };
        r.builtin_root(buf)?;
        let view = r.allocate_view(BufferView {
            buffer: buf,
            kind: k,
            offset: off as u32,
            length: len as u32,
            tracking,
        })?;
        if let Some(source) = source {
            r.builtin_root(view)?;
            self.copy(r, view, source, 0, Some(len), host)?;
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
    /// ECMA-262 §23.2.3.26: from a typed array, both views are witnessed and
    /// no script runs before the copy; from an array-like, the VM interleaves
    /// each element's read, conversion and store.
    fn copy(
        &self,
        r: &mut Realm,
        dst: V,
        src: V,
        start: usize,
        known: Option<usize>,
        host: &mut dyn Host,
    ) -> R<()> {
        if kind(src) != Some(K::TypedArray) {
            return r.typed_set_array_like(dst, src, start, known, host);
        }
        let (dest, bytes) = r.view_bytes(dst)?;
        bytes.ok_or_else(ty)?;
        let (source, bytes) = r.view_bytes(src)?;
        bytes.ok_or_else(ty)?;
        let len = source.length as usize;
        if len
            > (dest.length as usize)
                .checked_sub(start)
                .ok_or_else(range)?
        {
            return Err(range());
        }
        if exact_js_vm::bigint_element_kind(source.kind)
            != exact_js_vm::bigint_element_kind(dest.kind)
        {
            return Err(ty());
        }
        if source.kind == dest.kind {
            let width = width(source.kind)?;
            let from = source.offset as usize;
            let to = offset(dest, start, width)?;
            return self.copy_bytes(r, source.buffer, from, dest.buffer, to, len, width);
        }
        r.builtin_reserve(len.checked_mul(8).ok_or_else(range)?)?;
        let mut vals = Vec::with_capacity(len);
        for i in 0..len {
            r.builtin_spend(1)?;
            vals.push(self.read(r, src, i)?.ok_or_else(ty)?);
        }
        for (i, v) in vals.into_iter().enumerate() {
            r.builtin_spend(1)?;
            self.write(r, dst, start + i, v, host)?
        }
        Ok(())
    }
}
impl TypedArrays {
    fn call_data_number(
        &self,
        r: &mut Realm,
        receiver: V,
        kind: u8,
        set: bool,
        args: &[V],
        host: &mut dyn Host,
    ) -> R<V> {
        // ECMA-262 §25.3.1.5 and §25.3.1.6: the index and the value
        // convert, then the view is witnessed and bounded.
        if r.view(receiver)?.kind != 1 {
            return Err(ty());
        }
        let at = index(r.builtin_number(args.first().copied().unwrap_or(V::UNDEFINED), host)?)?;
        let value = if set {
            Some(r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?)
        } else {
            None
        };
        let little = args
            .get(if set { 2 } else { 1 })
            .is_some_and(|&v| r.builtin_truthy(v));
        let len = width(kind)?;
        let (view, part) = data_range(r, receiver, at, len)?;
        if let Some(n) = value {
            let bytes = r
                .writable_buffer(view.buffer)?
                .get_mut(part)
                .ok_or_else(range)?;
            encode(kind, n, bytes, little)?;
            Ok(V::UNDEFINED)
        } else {
            let bytes = r.buffer_bytes(view.buffer)?.get(part).ok_or_else(range)?;
            Ok(V::number(decode(kind, bytes, little)?))
        }
    }
}

/// Re-read the DataView after argument conversions and return its byte range.
pub fn data_range(
    r: &Realm,
    receiver: V,
    at: usize,
    width: usize,
) -> R<(BufferView, Range<usize>)> {
    let (view, bytes) = r.view_bytes(receiver)?;
    bytes.ok_or_else(ty)?;
    if byte_range(at, width)?.end > view.length as usize {
        return Err(range());
    }
    Ok((view, byte_range(offset(view, at, 1)?, width)?))
}

impl TypedArrayProvider for TypedArrays {
    fn constructor_name(&self, id: u16) -> Option<&'static [u8]> {
        if id == SHARED_BUFFER_ID {
            Some(b"SharedArrayBuffer")
        } else if id == u16::from(FLOAT16) {
            Some(b"Float16Array")
        } else {
            TYPES.get(usize::from(id)).copied()
        }
    }
    fn constructor_members(&self, id: u16) -> &'static [TypedMember] {
        if id == 0 {
            ARRAY_BUFFER_STATIC
        } else {
            &[]
        }
    }
    fn prototype_members(&self, id: u16) -> &'static [TypedMember] {
        match id {
            0 => ARRAY_BUFFER,
            1 => DATA_VIEW,
            SHARED_BUFFER_ID => SHARED_BUFFER,
            _ => TYPED_ARRAY,
        }
    }
    fn get_f64(&self, r: &mut Realm, view: V, index: V, host: &mut dyn Host) -> R<V> {
        self.call(r, BASE + 12, view, &[index, V::bool(true)], host)
    }
    fn is_constructor(&self, id: u16) -> bool {
        self.constructor_name(id).is_some()
    }
    fn global(&self, name: &[u8]) -> Option<u16> {
        if name == b"SharedArrayBuffer" {
            Some(SHARED_BUFFER_ID)
        } else if name == b"Float16Array" {
            Some(u16::from(FLOAT16))
        } else {
            TYPES.iter().position(|n| *n == name).map(|i| i as u16)
        }
    }
    fn width(&self, kind: u8) -> Option<usize> {
        width(kind).ok()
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
        let width = width(r.view(receiver)?.kind)?;
        self.view_property(r, receiver, name, width)
    }
    fn read_value(&self, r: &mut Realm, view: V, i: usize) -> R<Option<V>> {
        self.read(r, view, i)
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
        if self.is_constructor(id) {
            return self.construct(r, id as u8, args, host);
        }
        if let Some(method) = self.extended_method(id) {
            let width = if method == TypedArrayMethod::ToString {
                0
            } else {
                width(r.view(recv)?.kind)?
            };
            return r.typed_array_method(method, recv, args, host, width);
        }
        let method = id.checked_sub(BASE).ok_or_else(ty)?;
        if method == BUFFER_IS_VIEW {
            return Ok(V::bool(
                args.first()
                    .is_some_and(|&value| kind(value) == Some(K::TypedArray)),
            ));
        }
        if (23..=32).contains(&method) {
            return self.buffer_method(r, method, recv, args, host);
        }
        if method == 14 {
            if r.buffer_bounds(recv)?.shared {
                return Err(ty());
            }
            // ECMA-262 §25.1.6.7: after the species result, the receiver is
            // checked again and the copy clamps to its current length.
            let len = r.buffer_bytes(recv)?.len();
            let a = relative(r, args.first(), len, 0, host)?;
            let b = relative(r, args.get(1), len, len, host)?.max(a);
            let out = r.buffer_species_create(recv, b - a, host)?;
            r.builtin_root(out)?;
            let current = r.buffer_bytes(recv)?.len();
            if a < current {
                self.copy_bytes(r, recv, a, out, 0, (b - a).min(current - a), 1)?;
            }
            return Ok(out);
        }
        if let Some((kind, set)) = data_view_number(method) {
            return self.call_data_number(r, recv, kind, set, args, host);
        }
        if method >= 15 {
            let name = match method {
                15 if r.buffer_bounds(recv).is_ok_and(|bounds| !bounds.shared) => {
                    b"byteLength".as_slice()
                }
                16..=19 if kind(recv) == Some(K::TypedArray) && r.view(recv)?.kind != 1 => {
                    TYPED_ARRAY[usize::from(method - 12)].name
                }
                20..=22 if kind(recv) == Some(K::TypedArray) && r.view(recv)?.kind == 1 => {
                    DATA_VIEW[usize::from(method - 20)].name
                }
                _ => return Err(ty()),
            };
            return self.property(r, recv, name)?.ok_or_else(ty);
        }
        let (v, _) = r.view_bytes(recv)?;
        if method < 4 && v.kind == 1 {
            return Err(ty());
        }
        match method {
            0 => r.typed_slice(recv, args, host),
            1 => r.typed_subarray(recv, args, host),
            2 => r.typed_fill(recv, args, host),
            3 => {
                let off =
                    index(r.builtin_number(args.get(1).copied().unwrap_or(V::UNDEFINED), host)?)?;
                self.copy(r, recv, *args.first().ok_or_else(ty)?, off, None, host)?;
                Ok(V::UNDEFINED)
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

        fn call_sync(
            &mut self,
            op: u32,
            _: Vec<HostArg>,
        ) -> Result<exact_js_vm_api::HostValue, String> {
            panic!("unexpected synchronous host operation {op}")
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
            tracking: false,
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
