#![forbid(unsafe_code)]
//! Fixed-width views share a realm-owned byte buffer.
use exact_js_vm::{
    BufferView, BuiltinResult as R, HandleKind as K, JsValue as V, Realm, TypedArrayProvider,
};
use exact_js_vm_api::Failure;
pub struct TypedArrays;
const TYPES: [&[u8]; 10] = [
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
];
const WIDTH: [usize; 10] = [1, 1, 1, 1, 2, 2, 4, 4, 4, 8];
const METHODS: [&[u8]; 15] = [
    b"slice",
    b"subarray",
    b"fill",
    b"set",
    b"getUint8",
    b"setUint8",
    b"getInt32",
    b"setInt32",
    b"getUint32",
    b"setUint32",
    b"getFloat32",
    b"setFloat32",
    b"getFloat64",
    b"setFloat64",
    b"bufferSlice",
];
const BASE: u16 = 16;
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
fn relative(r: &Realm, arg: Option<&V>, len: usize, default: usize) -> usize {
    let Some(&v) = arg.filter(|&&v| v != V::UNDEFINED) else {
        return default;
    };
    let n = r.builtin_number(v).trunc();
    if n < 0. {
        (len as f64 + n).max(0.) as usize
    } else {
        (n as usize).min(len)
    }
}
fn kind(v: V) -> Option<K> {
    v.reference().map(|(k, _)| k)
}
fn offset(view: BufferView, i: usize) -> R<usize> {
    i.checked_mul(WIDTH[view.kind as usize])
        .and_then(|n| n.checked_add(view.offset as usize))
        .ok_or_else(range)
}
fn decode(kind: u8, bytes: &[u8], little: bool) -> R<f64> {
    let width = WIDTH[kind as usize];
    let mut raw = [0; 8];
    raw[..width].copy_from_slice(bytes.get(..width).ok_or_else(range)?);
    if !little {
        raw[..width].reverse()
    }
    let u = u64::from_le_bytes(raw);
    Ok(match kind {
        2 => u as i8 as f64,
        3 => u as u8 as f64,
        4 => u as i16 as f64,
        5 => u as u16 as f64,
        6 => u as i32 as f64,
        7 => u as u32 as f64,
        8 => f32::from_bits(u as u32) as f64,
        9 => f64::from_bits(u),
        _ => return Err(ty()),
    })
}
fn encode(kind: u8, n: f64, bytes: &mut [u8], little: bool) -> R<()> {
    let width = WIDTH[kind as usize];
    let bits = match kind {
        2..=7 => (n.trunc() % 4294967296.) as i64 as u64,
        8 => (n as f32).to_bits() as u64,
        9 => n.to_bits(),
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
    fn construct(&self, r: &mut Realm, k: u8, args: &[V]) -> R<V> {
        let arg = args.first().copied().unwrap_or(V::UNDEFINED);
        let width = WIDTH[k as usize];
        if k == 0 {
            return r.allocate_buffer(index(r.builtin_number(arg))?);
        }
        let (buf, off, len) = if kind(arg) == Some(K::ArrayBuffer) {
            let total = r.buffer_bytes(arg)?.len();
            let off = index(args.get(1).map_or(0., |v| r.builtin_number(*v)))?;
            let left = total.checked_sub(off).ok_or_else(range)?;
            if off % width != 0 {
                return Err(range());
            }
            let len = if let Some(v) = args.get(2).filter(|&&v| v != V::UNDEFINED) {
                index(r.builtin_number(*v))?
            } else {
                if left % width != 0 {
                    return Err(range());
                }
                left / width
            };
            if len > left / width {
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
                _ => index(r.builtin_number(arg))?,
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
            self.copy(r, view, arg, 0)?;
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
                let chunk = r.buffer_bytes(src)?[from..from + bytes].to_vec();
                r.writable_buffer(dst)?[to..to + bytes].copy_from_slice(&chunk)
            }
        }
        Ok(())
    }
    fn copy(&self, r: &mut Realm, dst: V, src: V, start: usize) -> R<()> {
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
            let width = WIDTH[v.kind as usize];
            let from = v.offset as usize;
            let to = offset(dest, start)?;
            self.copy_bytes(r, v.buffer, from, dest.buffer, to, len, width)?;
            return Ok(());
        }
        r.builtin_reserve(len.checked_mul(8).ok_or_else(range)?)?;
        let mut vals = Vec::with_capacity(len);
        for i in 0..len {
            r.builtin_spend(1)?;
            vals.push(if source.is_some() {
                self.read(r, src, i)?.ok_or_else(ty)?
            } else {
                r.array_element(src, i)?
            })
        }
        for (i, v) in vals.into_iter().enumerate() {
            r.builtin_spend(1)?;
            self.write(r, dst, start + i, v)?
        }
        Ok(())
    }
}
impl TypedArrayProvider for TypedArrays {
    fn is_constructor(&self, id: u16) -> bool {
        usize::from(id) < TYPES.len()
    }
    fn global(&self, name: &[u8]) -> Option<u16> {
        TYPES.iter().position(|n| *n == name).map(|i| i as u16)
    }
    fn valid(&self, v: BufferView, bytes: usize, detached: bool) -> bool {
        let Some(&w) = WIDTH.get(v.kind as usize) else {
            return false;
        };
        v.kind != 0
            && (v.offset as usize).is_multiple_of(w)
            && (detached
                || (v.offset as usize <= bytes
                    && v.length as usize <= (bytes - v.offset as usize) / w))
    }
    fn property(&self, r: &Realm, receiver: V, name: &[u8]) -> R<Option<V>> {
        if kind(receiver) == Some(K::ArrayBuffer) {
            return Ok(match name {
                b"byteLength" => Some(V::number(
                    r.buffer_bytes(receiver).map_or(0, <[u8]>::len) as f64
                )),
                b"slice" => Some(V::typed_method(BASE + 14)),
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
                v.length as f64 * WIDTH[v.kind as usize] as f64
            } else {
                0.
            })),
            b"byteOffset" => Some(V::number(if live { v.offset } else { 0 } as f64)),
            b"buffer" => Some(v.buffer),
            _ => METHODS[..14]
                .iter()
                .position(|&n| n == name)
                .filter(|&i| (i >= 4) == (v.kind == 1))
                .map(|i| V::typed_method(BASE + i as u16)),
        })
    }
    fn read(&self, r: &Realm, view: V, i: usize) -> R<Option<V>> {
        let v = r.view(view)?;
        if i >= v.length as usize || v.kind == 1 {
            return Ok(None);
        }
        let Ok(bytes) = r.buffer_bytes(v.buffer) else {
            return Ok(None);
        };
        Ok(Some(V::number(decode(
            v.kind,
            &bytes[offset(v, i)?..],
            true,
        )?)))
    }
    fn write(&self, r: &mut Realm, view: V, i: usize, value: V) -> R<()> {
        let v = r.view(view)?;
        if i >= v.length as usize || v.kind == 1 || r.buffer_bytes(v.buffer).is_err() {
            return Ok(());
        }
        let n = r.builtin_number(value);
        encode(
            v.kind,
            n,
            &mut r.writable_buffer(v.buffer)?[offset(v, i)?..],
            true,
        )
    }
    fn call(&self, r: &mut Realm, id: u16, recv: V, args: &[V]) -> R<V> {
        if id < TYPES.len() as u16 {
            return self.construct(r, id as u8, args);
        }
        let method = id.checked_sub(BASE).ok_or_else(ty)?;
        if method == 14 {
            let len = r.buffer_bytes(recv)?.len();
            let a = relative(r, args.first(), len, 0);
            let b = relative(r, args.get(1), len, len).max(a);
            let out = r.allocate_buffer(b - a)?;
            r.builtin_root(out)?;
            self.copy_bytes(r, recv, a, out, 0, b - a, 1)?;
            return Ok(out);
        }
        let v = r.view(recv)?;
        r.buffer_bytes(v.buffer)?;
        let len = v.length as usize;
        if method < 4 && v.kind == 1 {
            return Err(ty());
        }
        match method {
            0 | 1 => {
                let a = relative(r, args.first(), len, 0);
                let b = relative(r, args.get(1), len, len).max(a);
                let sub = r.allocate_view(BufferView {
                    offset: offset(v, a)?.try_into().map_err(|_| range())?,
                    length: (b - a) as u32,
                    ..v
                })?;
                if method == 1 {
                    return Ok(sub);
                }
                r.builtin_root(sub)?;
                self.construct(r, v.kind, &[sub])
            }
            2 => {
                let n = args.first().map_or(f64::NAN, |&v| r.builtin_number(v));
                let a = relative(r, args.get(1), len, 0);
                let b = relative(r, args.get(2), len, len).max(a);
                for start in (a..b).step_by(4096) {
                    let end = start.saturating_add(4096).min(b);
                    r.builtin_spend(end - start)?;
                    let out = &mut r.writable_buffer(v.buffer)?[offset(v, start)?..offset(v, end)?];
                    for elem in out.chunks_exact_mut(WIDTH[v.kind as usize]) {
                        encode(v.kind, n, elem, true)?
                    }
                }
                Ok(recv)
            }
            3 => {
                let off = index(args.get(1).map_or(0., |&v| r.builtin_number(v)))?;
                self.copy(r, recv, *args.first().ok_or_else(ty)?, off)?;
                Ok(V::UNDEFINED)
            }
            4..=13 if v.kind == 1 => {
                let k = [3, 6, 7, 8, 9][((method - 4) / 2) as usize];
                let set = method % 2 == 1;
                let i = index(args.first().map_or(0., |&v| r.builtin_number(v)))?;
                if i.checked_add(WIDTH[k as usize]).is_none_or(|end| end > len) {
                    return Err(range());
                }
                let at = v.offset as usize + i;
                let le = args
                    .get(if set { 2 } else { 1 })
                    .is_some_and(|&v| r.builtin_truthy(v));
                if set {
                    let n = args.get(1).map_or(f64::NAN, |&v| r.builtin_number(v));
                    encode(k, n, &mut r.writable_buffer(v.buffer)?[at..], le)?;
                    Ok(V::UNDEFINED)
                } else {
                    Ok(V::number(decode(k, &r.buffer_bytes(v.buffer)?[at..], le)?))
                }
            }
            _ => Err(ty()),
        }
    }
}
