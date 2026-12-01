//! Typed arrays, the floor's own: an `ArrayBuffer` holds its bytes in a
//! record the collector copies without reading (a string's kind), and a
//! view is a flagged record holding its buffer, offset, length and element
//! type. Elements are read and written where an indexed access has missed
//! the array fast path, so arrays and ordinary records never test for them.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

/// The flag of a buffer or a view: never a proxy's.
pub const F_TYPED: u64 = F_CTOR;

const NAMES: [&[u8]; 12] = [
    b"Int8Array",
    b"Uint8Array",
    b"Uint8ClampedArray",
    b"Int16Array",
    b"Uint16Array",
    b"Int32Array",
    b"Uint32Array",
    b"Float32Array",
    b"Float64Array",
    b"BigInt64Array",
    b"BigUint64Array",
    b"Float16Array",
];
const WIDTH: [usize; 12] = [1, 1, 1, 2, 2, 4, 4, 4, 8, 8, 8, 2];
/// The kinds whose elements are BigInts.
pub const BIG_KINDS: usize = 9;
/// The kind whose elements are binary16 numbers.
pub const FLOAT16: usize = 11;

/// A BigInt's low 64 bits, two's complement for a negative one.
pub(crate) unsafe fn big_bits(vm: &Vm, v: V) -> u64 {
    let b = vm.bytes(v);
    let word = |i: usize| -> u64 {
        b.get(4 + 4 * i..8 + 4 * i)
            .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as u64)
    };
    let low = word(0) | word(1) << 32;
    if b[0] == 1 {
        low.wrapping_neg()
    } else {
        low
    }
}
/// The BigInt of a 64-bit element: its sign word, then its limbs.
pub(crate) unsafe fn big_of(vm: &mut Vm, bits: u64, signed: bool) -> V {
    let negative = signed && (bits as i64) < 0;
    let magnitude = if negative { bits.wrapping_neg() } else { bits };
    let mut bytes = (negative as u32).to_le_bytes().to_vec();
    if magnitude != 0 {
        bytes.extend((magnitude as u32).to_le_bytes());
        if magnitude >> 32 != 0 {
            bytes.extend(((magnitude >> 32) as u32).to_le_bytes());
        }
    }
    let words = 2 + bytes.len().div_ceil(8);
    let p = vm.alloc(words);
    *p = header(0, K_BIG, 0, 0);
    *p.add(1) = bytes.len() as u64;
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(2) as *mut u8, bytes.len());
    strv(p)
}

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}
/// A kind's element width in bytes.
pub fn width(kind: usize) -> usize {
    WIDTH[kind]
}
pub fn type_of(name: &[u8]) -> Option<usize> {
    NAMES.iter().position(|n| *n == name)
}

/// A view's parts: buffer, byte offset, length in elements, type.
#[derive(Clone, Copy)]
pub struct View {
    pub buffer: V,
    pub offset: usize,
    pub length: usize,
    pub kind: usize,
    /// The buffer is detached, or no longer reaches the view's bytes.
    pub out: bool,
}

impl Vm {
    unsafe fn hidden_of(&mut self, o: V, name: &[u8]) -> Option<V> {
        let atom = self.atom(name);
        self.own(o, atom).map(|(s, _, _)| *s)
    }
    /// A buffer's bytes and its length now: a resizable buffer holds its
    /// maximum and keeps its length apart; a detached one has none.
    pub unsafe fn buffer_bytes(&mut self, buffer: V) -> Option<(*mut u8, usize)> {
        let bytes = self.hidden_of(buffer, b"\0bufferBytes")?;
        let p = ptr(bytes).add(2) as *mut u8;
        if self.hidden_of(buffer, b"\0bufferDetached").is_some() {
            return Some((p, 0));
        }
        let length = match self.hidden_of(buffer, b"\0bufferLength") {
            Some(n) => as_int(n) as usize,
            None => *ptr(bytes).add(1) as usize,
        };
        Some((p, length))
    }
    pub unsafe fn buffer_detached(&mut self, buffer: V) -> bool {
        self.hidden_of(buffer, b"\0bufferDetached").is_some()
    }
    /// A resizable buffer's maximum length.
    pub unsafe fn buffer_max(&mut self, buffer: V) -> Option<usize> {
        self.hidden_of(buffer, b"\0bufferMax")
            .map(|n| as_int(n) as usize)
    }
    pub unsafe fn is_buffer(&mut self, v: V) -> bool {
        is_kind(v, K_OBJ) && *ptr(v) & (F_TYPED << 40) != 0 && self.buffer_bytes(v).is_some()
    }
    /// The view's parts, when `v` is a typed array.
    pub unsafe fn view(&mut self, v: V) -> Option<View> {
        if !is_kind(v, K_OBJ) || *ptr(v) & (F_TYPED << 40) == 0 {
            return None;
        }
        let buffer = self.hidden_of(v, b"\0viewBuffer")?;
        let offset = as_int(self.hidden_of(v, b"\0viewOffset")?) as usize;
        let length = as_int(self.hidden_of(v, b"\0viewLength")?) as usize;
        let kind = as_int(self.hidden_of(v, b"\0viewType")?) as usize;
        if kind == crate::dataview::DATA_VIEW {
            return None;
        }
        // A view on a resizable buffer made without a length tracks it;
        // any view whose bytes the buffer no longer has is out of bounds.
        let (_, size) = self.buffer_bytes(buffer)?;
        let detached = self.buffer_detached(buffer);
        let tracks = self.hidden_of(v, b"\0viewTracks").is_some();
        let (length, out) = if detached || offset > size {
            (0, true)
        } else if tracks {
            ((size - offset) / WIDTH[kind], false)
        } else if offset + length * WIDTH[kind] > size {
            (0, true)
        } else {
            (length, false)
        };
        Some(View {
            buffer,
            offset,
            length,
            kind,
            out,
        })
    }
    /// A new buffer of `n` zero bytes.
    pub unsafe fn new_buffer(&mut self, n: usize) -> Run<V> {
        if n > 1 << 30 {
            return Err(self.leaves_out("a buffer of more than 2^30 bytes is left out"));
        }
        self.make_room(48 + n / 8)?;
        let proto = self.collection_proto(b"ArrayBuffer");
        let shape = self.root_shape(proto, K_OBJ, 2);
        let o = self.new_object(shape);
        self.scratch.push(o);
        let bytes = self.new_string(&vec![0u8; n]);
        let o = self.scratch.pop().unwrap();
        let atom = self.atom(b"\0bufferBytes");
        self.add(o, atom, A_HIDDEN, bytes);
        *ptr(o) |= F_TYPED << 40;
        Ok(o)
    }
    /// A view of type `kind` on `buffer`.
    pub unsafe fn new_view(
        &mut self,
        kind: usize,
        buffer: V,
        offset: usize,
        length: usize,
    ) -> Run<V> {
        self.scratch.push(buffer);
        let made = self.make_room(48);
        let buffer = self.scratch.pop().unwrap();
        made?;
        self.scratch.push(buffer);
        let proto = self.collection_proto(NAMES[kind]);
        let shape = self.root_shape(proto, K_OBJ, 4);
        let o = self.new_object(shape);
        let buffer = self.scratch.pop().unwrap();
        for (name, v) in [
            (&b"\0viewBuffer"[..], buffer),
            (b"\0viewOffset", int(offset as i32)),
            (b"\0viewLength", int(length as i32)),
            (b"\0viewType", int(kind as i32)),
        ] {
            let atom = self.atom(name);
            self.add(o, atom, A_HIDDEN, v);
        }
        *ptr(o) |= F_TYPED << 40;
        Ok(o)
    }
    pub unsafe fn view_get(&mut self, v: View, i: usize) -> V {
        if i >= v.length {
            return UNDEF;
        }
        let (base, _) = self.buffer_bytes(v.buffer).unwrap();
        let at = base.add(v.offset + i * WIDTH[v.kind]);
        let mut b = [0u8; 8];
        std::ptr::copy_nonoverlapping(at, b.as_mut_ptr(), WIDTH[v.kind]);
        match v.kind {
            FLOAT16 => num(exact_js_builtins_core::binary16::decode(
                u16::from_le_bytes([b[0], b[1]]),
            )),
            9 => big_of(self, u64::from_le_bytes(b), true),
            10 => big_of(self, u64::from_le_bytes(b), false),
            0 => int(b[0] as i8 as i32),
            1 | 2 => int(b[0] as i32),
            3 => int(i16::from_le_bytes([b[0], b[1]]) as i32),
            4 => int(u16::from_le_bytes([b[0], b[1]]) as i32),
            5 => int(i32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            6 => num(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            7 => num(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            _ => num(f64::from_le_bytes(b)),
        }
    }
    pub unsafe fn view_set(&mut self, v: View, i: usize, x: V) -> Run<()> {
        if v.kind == FLOAT16 {
            let n = self.to_number(x)?;
            if i < v.length {
                let bits = exact_js_builtins_core::binary16::encode(n).to_le_bytes();
                let (base, _) = self.buffer_bytes(v.buffer).unwrap();
                std::ptr::copy_nonoverlapping(bits.as_ptr(), base.add(v.offset + i * 2), 2);
            }
            return Ok(());
        }
        if v.kind >= BIG_KINDS {
            // ToBigInt: a BigInt, a boolean, or text that parses as one.
            let x = self.primitive(x, false)?;
            let big = if crate::bigints::is_big(x) {
                x
            } else if x >> 48 == T_BOOL >> 48 {
                self.big_from_number(if x == TRUE { 1.0 } else { 0.0 })?
            } else if is_str(x) && kind_of(ptr(x)) == K_STR {
                let text = self.bytes(x).to_vec();
                match self.big_parse(&text)? {
                    Some(b) => b,
                    None => {
                        return Err(self.type_error("SyntaxError: a string that is not a BigInt"))
                    }
                }
            } else {
                return Err(self.type_error("a BigInt typed array's element that is not a BigInt"));
            };
            if i >= v.length {
                return Ok(());
            }
            let bits = big_bits(self, big);
            let (base, _) = self.buffer_bytes(v.buffer).unwrap();
            let at = base.add(v.offset + i * 8);
            std::ptr::copy_nonoverlapping(bits.to_le_bytes().as_ptr(), at, 8);
            return Ok(());
        }
        let n = self.to_number(x)?;
        if i >= v.length {
            return Ok(());
        }
        let int_of = |n: f64| -> i64 {
            if n.is_finite() {
                (n.trunc() % 4294967296.0) as i64
            } else {
                0
            }
        };
        let bytes: Vec<u8> = match v.kind {
            0 | 1 => vec![int_of(n) as u8],
            2 => {
                let c = if n.is_nan() { 0.0 } else { n.clamp(0.0, 255.0) };
                let r = c.round();
                let r = if (c - c.floor() - 0.5).abs() < f64::EPSILON && r % 2.0 != 0.0 {
                    r - 1.0
                } else {
                    r
                };
                vec![r as u8]
            }
            3 | 4 => (int_of(n) as u16).to_le_bytes().to_vec(),
            5 | 6 => (int_of(n) as u32).to_le_bytes().to_vec(),
            7 => (n as f32).to_le_bytes().to_vec(),
            _ => n.to_le_bytes().to_vec(),
        };
        let (base, _) = self.buffer_bytes(v.buffer).unwrap();
        let at = base.add(v.offset + i * WIDTH[v.kind]);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
        Ok(())
    }
}

/// `new ArrayBuffer(length)`.
pub unsafe fn construct_buffer(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    let n = vm.to_number(arg(args, argc, 0))?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if !(0.0..=9007199254740991.0).contains(&n) {
        return Err(vm.type_error("RangeError: an invalid array buffer length"));
    }
    let options = arg(args, argc, 1);
    let max = if is_obj(options) {
        let a = vm.atom(b"maxByteLength");
        match vm.get(options, a)? {
            UNDEF => None,
            m => {
                let m = vm.to_number(m)?;
                let m = if m.is_nan() { 0.0 } else { m.trunc() };
                if !(0.0..=9007199254740991.0).contains(&m) || n > m {
                    return Err(vm.type_error("RangeError: an invalid maximum buffer length"));
                }
                Some(m as usize)
            }
        }
    } else {
        None
    };
    let Some(max) = max else {
        return vm.new_buffer(n as usize);
    };
    resizable(vm, n as usize, max)
}
/// A resizable buffer: its maximum's bytes, its length kept apart.
unsafe fn resizable(vm: &mut Vm, n: usize, max: usize) -> Run<V> {
    let b = vm.new_buffer(max)?;
    vm.scratch.push(b);
    let made = vm.make_room(16);
    let b = vm.scratch.pop().unwrap();
    made?;
    for (name, v) in [(&b"\0bufferLength"[..], n), (b"\0bufferMax", max)] {
        let a = vm.atom(name);
        vm.add(b, a, A_HIDDEN, int(v as i32));
    }
    Ok(b)
}
unsafe fn this_buffer(vm: &mut Vm, this: V, what: &str) -> Run<()> {
    if !vm.is_buffer(this) {
        return Err(vm.type_error(&format!(
            "ArrayBuffer.prototype.{what} of a value that is not one"
        )));
    }
    if vm.buffer_detached(this) {
        return Err(vm.type_error(&format!(
            "ArrayBuffer.prototype.{what} of a detached buffer"
        )));
    }
    Ok(())
}
/// `buffer.resize(newLength)`.
pub unsafe fn resize(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    this_buffer(vm, this, "resize")?;
    let Some(max) = vm.buffer_max(this) else {
        return Err(vm.type_error("resizing a buffer that is not resizable"));
    };
    // ToIndex, which may run a program, then the buffer as it is after.
    vm.scratch.push(this);
    let n = vm.to_number(arg(args, argc, 0));
    let this = vm.scratch.pop().unwrap();
    let n = n?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if !(0.0..=9007199254740991.0).contains(&n) {
        return Err(vm.type_error("RangeError: an invalid buffer length"));
    }
    if vm.buffer_detached(this) {
        return Err(vm.type_error("resizing a detached buffer"));
    }
    if n > max as f64 {
        return Err(vm.type_error("RangeError: a length past the buffer's maximum"));
    }
    let (p, old) = vm.buffer_bytes(this).unwrap();
    let n = n as usize;
    vm.visit(n.abs_diff(old) as u64)?;
    if n > old {
        std::ptr::write_bytes(p.add(old), 0, n - old);
    }
    let a = vm.atom(b"\0bufferLength");
    *vm.own(this, a).unwrap().0 = int(n as i32);
    Ok(UNDEF)
}
/// `buffer.transfer(newLength)` and `transferToFixedLength`: a new buffer
/// with the bytes, the old one detached.
unsafe fn transfer_with(vm: &mut Vm, this: V, args: *mut V, argc: usize, fixed: bool) -> Run<V> {
    this_buffer(vm, this, "transfer")?;
    let (_, old) = vm.buffer_bytes(this).unwrap();
    // ToIndex, which may run a program, then the buffer as it is after.
    vm.scratch.push(this);
    let n = match arg(args, argc, 0) {
        UNDEF => Ok(old as f64),
        v => vm.to_number(v),
    };
    let this = vm.scratch.pop().unwrap();
    let n = n?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if !(0.0..=9007199254740991.0).contains(&n) {
        return Err(vm.type_error("RangeError: an invalid buffer length"));
    }
    if vm.buffer_detached(this) {
        return Err(vm.type_error("transferring a detached buffer"));
    }
    let n = n as usize;
    let max = if fixed { None } else { vm.buffer_max(this) };
    if max.is_some_and(|m| n > m) {
        return Err(vm.type_error("RangeError: a length past the buffer's maximum"));
    }
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let made = match max {
        Some(m) => resizable(vm, n, m),
        None => vm.new_buffer(n),
    };
    let this = vm.scratch[at];
    vm.scratch.truncate(at);
    let out = made?;
    let (from, old) = vm.buffer_bytes(this).unwrap();
    let (to, _) = vm.buffer_bytes(out).unwrap();
    vm.visit(n.min(old) as u64)?;
    std::ptr::copy_nonoverlapping(from, to, n.min(old));
    vm.scratch.push(out);
    let made = vm.make_room(16);
    let out = vm.scratch.pop().unwrap();
    made?;
    let a = vm.atom(b"\0bufferDetached");
    vm.add(this, a, A_HIDDEN, TRUE);
    Ok(out)
}
pub unsafe fn transfer(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    transfer_with(vm, this, args, argc, false)
}
pub unsafe fn transfer_fixed(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    transfer_with(vm, this, args, argc, true)
}
/// `new <Type>Array(length | array | typed array | iterable | buffer, ...)`.
pub unsafe fn construct_view(vm: &mut Vm, kind: usize, args: *mut V, argc: usize) -> Run<V> {
    let first = arg(args, argc, 0);
    let width = WIDTH[kind];
    if vm.is_buffer(first) {
        let (_, size) = vm.buffer_bytes(first).unwrap();
        let offset = match arg(args, argc, 1) {
            UNDEF => 0.0,
            o => vm.to_number(o)?.trunc(),
        };
        if offset < 0.0 || offset as usize % width != 0 || offset as usize > size {
            return Err(vm.type_error("RangeError: an invalid typed array offset"));
        }
        let offset = offset as usize;
        let tracks = arg(args, argc, 2) == UNDEF && vm.buffer_max(*args).is_some();
        let length = match arg(args, argc, 2) {
            UNDEF if tracks => 0,
            UNDEF => {
                if (size - offset) % width != 0 {
                    return Err(vm.type_error("RangeError: an invalid typed array length"));
                }
                (size - offset) / width
            }
            l => {
                let l = vm.to_number(l)?.trunc();
                if l < 0.0 || offset + l as usize * width > size {
                    return Err(vm.type_error("RangeError: an invalid typed array length"));
                }
                l as usize
            }
        };
        let view = vm.new_view(kind, *args, offset, length)?;
        if tracks {
            vm.scratch.push(view);
            let made = vm.make_room(8);
            let view = vm.scratch.pop().unwrap();
            made?;
            let a = vm.atom(b"\0viewTracks");
            vm.add(view, a, A_HIDDEN, TRUE);
            return Ok(view);
        }
        return Ok(view);
    }
    if !is_obj(first) {
        let n = match first {
            UNDEF => 0.0,
            v => vm.to_number(v)?,
        };
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if n < 0.0 {
            return Err(vm.type_error("RangeError: an invalid typed array length"));
        }
        let buffer = vm.new_buffer(n as usize * width)?;
        return vm.new_view(kind, buffer, 0, n as usize);
    }
    // From an array-like or iterable: its items converted.
    let items = if let Some(v) = vm.view(first) {
        (0..v.length).map(|i| vm.view_get(v, i)).collect::<Vec<_>>()
    } else {
        let method = vm.get(first, vm.iterator_atom)?;
        let first = arg(args, argc, 0);
        if matches!(method, UNDEF | NULL) {
            crate::arrays::array_like(vm, first)?
        } else {
            crate::reflect::iterate_all(vm, first)?
        }
    };
    let at = vm.scratch.len();
    vm.scratch.extend_from_slice(&items);
    let made = vm.new_buffer(items.len() * width);
    let out = made.and_then(|buffer| vm.new_view(kind, buffer, 0, items.len()));
    let out = out.and_then(|view| {
        let v = vm.view(view).unwrap();
        for i in 0..items.len() {
            vm.view_set(v, i, vm.scratch[at + i])?;
        }
        Ok(view)
    });
    vm.scratch.truncate(at);
    out
}
/// The accessors of a view or a buffer, read off the record.
pub unsafe fn typed_member(vm: &mut Vm, o: V, atom: u32) -> Run<Option<V>> {
    let name = vm.atom_values[atom as usize];
    if !(is_str(name) && kind_of(ptr(name)) == K_STR) {
        return Ok(None);
    }
    let name = vm.bytes(name).to_vec();
    if let Some(v) = vm.view(o) {
        return Ok(match name.as_slice() {
            b"length" => Some(int(v.length as i32)),
            b"byteLength" => Some(int((v.length * WIDTH[v.kind]) as i32)),
            b"byteOffset" => Some(int(v.offset as i32)),
            b"buffer" => Some(v.buffer),
            b"BYTES_PER_ELEMENT" => Some(int(WIDTH[v.kind] as i32)),
            _ => None,
        });
    }
    if let Some((buffer, offset, length)) = vm.data_view(o) {
        return Ok(match name.as_slice() {
            b"buffer" => Some(buffer),
            b"byteLength" => Some(int(length as i32)),
            b"byteOffset" => Some(int(offset as i32)),
            _ => None,
        });
    }
    if vm.is_buffer(o) {
        let (_, size) = vm.buffer_bytes(o).unwrap();
        let max = vm.buffer_max(o);
        let detached = vm.buffer_detached(o);
        return Ok(match name.as_slice() {
            b"byteLength" => Some(int(size as i32)),
            b"detached" => Some(boolean(detached)),
            b"resizable" => Some(boolean(max.is_some())),
            b"maxByteLength" if detached => Some(int(0)),
            b"maxByteLength" => Some(int(max.unwrap_or(size) as i32)),
            _ => None,
        });
    }
    Ok(None)
}
unsafe fn this_view(vm: &mut Vm, this: V, what: &str) -> Run<View> {
    match vm.view(this) {
        Some(v) if v.out => Err(vm.type_error(&format!(
            "{what} of a typed array whose buffer is detached or out of bounds"
        ))),
        Some(v) => Ok(v),
        None => Err(vm.type_error(&format!("{what} of a value that is not a typed array"))),
    }
}
fn bound(n: f64, len: usize) -> usize {
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n.min(len as f64) as usize
    }
}
/// `ta.set(source, offset)`.
pub unsafe fn set(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "set")?;
    let offset = match arg(args, argc, 1) {
        UNDEF => 0.0,
        o => vm.to_number(o)?.trunc(),
    };
    let source = arg(args, argc, 0);
    let items = if let Some(s) = vm.view(source) {
        (0..s.length).map(|i| vm.view_get(s, i)).collect::<Vec<_>>()
    } else if is_kind(source, K_ARR) {
        (0..vm.array_len(source))
            .map(|i| vm.array_get(source, i))
            .map(|x| if x == HOLE { UNDEF } else { x })
            .collect()
    } else {
        return Err(vm.leaves_out("set from a value that is not an array is left out"));
    };
    if offset < 0.0 || offset as usize + items.len() > v.length {
        return Err(vm.type_error("RangeError: a typed array set out of range"));
    }
    for (i, x) in items.into_iter().enumerate() {
        let v = vm.view(this).unwrap();
        vm.view_set(v, offset as usize + i, x)?;
    }
    Ok(UNDEF)
}
/// The arguments at `which` as numbers (`NaN` where absent), converted in
/// order while the receiver is held: a conversion may run a program that
/// collects, detaches or resizes. The receiver comes back with them.
unsafe fn converted(
    vm: &mut Vm,
    this: V,
    args: *mut V,
    argc: usize,
    which: &[usize],
) -> Run<(V, [f64; 3])> {
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let mut out = [f64::NAN; 3];
    for (k, &i) in which.iter().enumerate() {
        let x = arg(args, argc, i);
        if x == UNDEF {
            continue;
        }
        match vm.to_number(x) {
            Ok(n) => out[k] = n,
            Err(e) => {
                vm.scratch.truncate(at);
                return Err(e);
            }
        }
    }
    let this = vm.scratch.pop().unwrap();
    Ok((this, out))
}
/// An index argument relative to `len`, `absent` where it was absent.
fn relative(n: f64, len: usize, absent: usize, given: bool) -> usize {
    if given {
        bound(n, len)
    } else {
        absent
    }
}
/// TypedArraySpeciesCreate where the floor makes the receiver's own kind:
/// a `constructor` other than the kind's own (or `undefined`) is refused.
unsafe fn plain_species(vm: &mut Vm, this: V, kind: usize) -> Run<V> {
    vm.scratch.push(this);
    let c = vm.get(this, vm.constructor_atom);
    let this = vm.scratch.pop().unwrap();
    let c = c?;
    if c == UNDEF || vm.is_builtin_named(c, NAMES[kind]) {
        Ok(this)
    } else {
        Err(vm.leaves_out("a typed array's species constructor is left out"))
    }
}
/// `ta.subarray(begin, end)`: a view on the same buffer.
pub unsafe fn subarray(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "subarray")?;
    let (this, [b, e, _]) = converted(vm, this, args, argc, &[0, 1])?;
    let b = relative(b, v.length, 0, arg(args, argc, 0) != UNDEF);
    let e = relative(e, v.length, v.length, arg(args, argc, 1) != UNDEF);
    let this = plain_species(vm, this, v.kind)?;
    let Some(v) = vm.view(this) else {
        return Err(vm.type_error("subarray of a value that is not a typed array"));
    };
    vm.new_view(
        v.kind,
        v.buffer,
        v.offset + b * WIDTH[v.kind],
        e.saturating_sub(b),
    )
}
/// `ta.slice(begin, end)`: a copy.
pub unsafe fn slice(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "slice")?;
    let (this, [b, e, _]) = converted(vm, this, args, argc, &[0, 1])?;
    let b = relative(b, v.length, 0, arg(args, argc, 0) != UNDEF);
    let e = relative(e, v.length, v.length, arg(args, argc, 1) != UNDEF);
    let this = plain_species(vm, this, v.kind)?;
    let n = e.saturating_sub(b);
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let buffer = vm.new_buffer(n * WIDTH[v.kind]);
    let out = buffer.and_then(|buffer| vm.new_view(v.kind, buffer, 0, n));
    let out = out.and_then(|copy| {
        if n == 0 {
            return Ok(copy);
        }
        // The source as it is now: a conversion may have detached or
        // shrunk it.
        let src = match vm.view(vm.scratch[at]) {
            Some(src) if !src.out => src,
            _ => {
                return Err(vm.type_error(
                    "slice of a typed array whose buffer is detached or out of bounds",
                ))
            }
        };
        let dst = vm.view(copy).unwrap();
        let (s, _) = vm.buffer_bytes(src.buffer).unwrap();
        let (d, _) = vm.buffer_bytes(dst.buffer).unwrap();
        let end = e.min(src.length);
        let bytes = end.saturating_sub(b) * WIDTH[v.kind];
        // SAFETY: the source's bytes from `b` to `end` are within its
        // view, the copy has room for `n >= end - b` elements, and the two
        // are distinct buffers.
        std::ptr::copy_nonoverlapping(s.add(src.offset + b * WIDTH[v.kind]), d, bytes);
        Ok(copy)
    });
    vm.scratch.truncate(at);
    out
}
/// `ta.fill(value, begin, end)`: the value converted once.
pub unsafe fn fill(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "fill")?;
    let value = arg(args, argc, 0);
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let x = if v.kind >= BIG_KINDS && v.kind != FLOAT16 {
        if !crate::bigints::is_big(value) {
            vm.scratch.truncate(at);
            return Err(vm.leaves_out("a BigInt array filled with a value to convert is left out"));
        }
        value
    } else {
        match vm.to_number(value) {
            Ok(n) => num(n),
            Err(e) => {
                vm.scratch.truncate(at);
                return Err(e);
            }
        }
    };
    vm.scratch.push(x);
    let this = vm.scratch[at];
    let out = (|| -> Run<V> {
        let (this, [b, e, _]) = converted(vm, this, args, argc, &[1, 2])?;
        let b = relative(b, v.length, 0, arg(args, argc, 1) != UNDEF);
        let e = relative(e, v.length, v.length, arg(args, argc, 2) != UNDEF);
        vm.scratch[at] = this;
        let v = this_view(vm, this, "fill")?;
        for i in b..e.min(v.length) {
            vm.visit(1)?;
            let v = vm.view(vm.scratch[at]).unwrap();
            vm.view_set(v, i, vm.scratch[at + 1])?;
        }
        Ok(vm.scratch[at])
    })();
    vm.scratch.truncate(at);
    out
}
/// `ta.at(i)`, `indexOf`, `includes` and `join`, over the elements.
pub unsafe fn at(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "at")?;
    let (this, [n, _, _]) = converted(vm, this, args, argc, &[0])?;
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    let i = if n < 0.0 { v.length as f64 + n } else { n };
    let Some(v) = vm.view(this) else {
        return Ok(UNDEF);
    };
    if v.out || i < 0.0 || i >= v.length as f64 {
        return Ok(UNDEF);
    }
    Ok(vm.view_get(v, i as usize))
}
/// `indexOf` and `includes`: the start converted first; an element the
/// buffer no longer holds is absent to `indexOf` and `undefined` to
/// `includes`, which also finds `NaN`.
unsafe fn search(
    vm: &mut Vm,
    this: V,
    args: *mut V,
    argc: usize,
    includes: bool,
) -> Run<Option<usize>> {
    let v = this_view(vm, this, if includes { "includes" } else { "indexOf" })?;
    let len = v.length;
    if len == 0 {
        return Ok(None);
    }
    let (this, [n, _, _]) = converted(vm, this, args, argc, &[1])?;
    let n = if arg(args, argc, 1) == UNDEF || n.is_nan() {
        0.0
    } else {
        n.trunc()
    };
    if n == f64::INFINITY {
        return Ok(None);
    }
    let start = if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n as usize
    };
    let x = arg(args, argc, 0);
    let nan = is_num(x) && to_f64(x).is_nan();
    for i in start..len {
        vm.visit(1)?;
        let e = match vm.view(this) {
            Some(v) if !v.out && i < v.length => Some(vm.view_get(v, i)),
            _ => None,
        };
        let found = match e {
            None => includes && x == UNDEF,
            Some(e) => {
                vm.strict_eq(e, x)
                    || (is_num(x) && is_num(e) && to_f64(x) == to_f64(e))
                    || (includes && nan && is_num(e) && to_f64(e).is_nan())
            }
        };
        if found {
            return Ok(Some(i));
        }
    }
    Ok(None)
}
pub unsafe fn index_of(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(search(vm, this, args, argc, false)?.map_or(int(-1), |i| int(i as i32)))
}
pub unsafe fn includes(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    Ok(boolean(search(vm, this, args, argc, true)?.is_some()))
}
pub unsafe fn join(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    let v = this_view(vm, this, "join")?;
    let sep = match arg(args, argc, 0) {
        UNDEF => b",".to_vec(),
        s => vm.to_text(s)?,
    };
    let mut out = vec![];
    for i in 0..v.length {
        vm.visit(1)?;
        if i > 0 {
            out.extend_from_slice(&sep);
        }
        let x = vm.view_get(v, i);
        out.extend(vm.to_text(x)?);
    }
    vm.make_room(4 + out.len() / 8)?;
    Ok(vm.new_string(&out))
}
/// `ArrayBuffer.isView(v)`.
pub unsafe fn is_view(vm: &mut Vm, _: V, args: *mut V, argc: usize) -> Run<V> {
    // A typed array or a DataView: both have [[ViewedArrayBuffer]].
    let v = arg(args, argc, 0);
    Ok(boolean(vm.view(v).is_some() || vm.data_view(v).is_some()))
}
/// `buffer.slice(begin, end)`.
pub unsafe fn buffer_slice(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
    if !vm.is_buffer(this) {
        return Err(vm.type_error("slice of a value that is not an array buffer"));
    }
    if vm.buffer_detached(this) {
        return Err(vm.type_error("slice of a detached buffer"));
    }
    let (_, size) = vm.buffer_bytes(this).unwrap();
    let at = vm.scratch.len();
    vm.scratch.push(this);
    let out = (|| -> Run<V> {
        let (b, e) = (arg(args, argc, 0), arg(args, argc, 1));
        let b = bound(if b == UNDEF { 0.0 } else { vm.to_number(b)? }, size);
        let e = bound(
            if e == UNDEF {
                size as f64
            } else {
                vm.to_number(e)?
            },
            size,
        );
        let n = e.saturating_sub(b);
        // The floor makes a plain buffer: a species it would ignore is
        // refused.
        let c = vm.get(vm.scratch[at], vm.constructor_atom)?;
        if c != UNDEF && !vm.is_builtin_named(c, b"ArrayBuffer") {
            return Err(vm.leaves_out("an array buffer's species constructor is left out"));
        }
        let copy = vm.new_buffer(n)?;
        // The source as it is now: a conversion may have detached or
        // shrunk it.
        let source = vm.scratch[at];
        if vm.buffer_detached(source) {
            return Err(vm.type_error("slice of a buffer detached while its arguments converted"));
        }
        let (s, now) = vm.buffer_bytes(source).unwrap();
        let (d, _) = vm.buffer_bytes(copy).unwrap();
        let count = now.saturating_sub(b).min(n);
        // SAFETY: `count` bytes from `b` lie within the source's present
        // length, and the copy, a fresh buffer, has `n >= count` bytes.
        std::ptr::copy_nonoverlapping(s.add(b), d, count);
        Ok(copy)
    })();
    vm.scratch.truncate(at);
    out
}

macro_rules! getters {
    ($($f:ident, $name:literal, $what:literal, $test:ident;)*) => {$(
        /// A built-in accessor's getter, its receiver checked.
        pub unsafe fn $f(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
            if !$test(vm, this) {
                return Err(vm.type_error(concat!("get ", $name, " of a value that is not ", $what)));
            }
            let a = vm.atom($name.as_bytes());
            Ok(typed_member(vm, this, a)?.unwrap_or(UNDEF))
        }
    )*};
}
unsafe fn a_view(vm: &mut Vm, v: V) -> bool {
    vm.view(v).is_some()
}
unsafe fn a_buffer(vm: &mut Vm, v: V) -> bool {
    vm.is_buffer(v)
}
getters! {
    get_length, "length", "a typed array", a_view;
    get_byte_length, "byteLength", "a typed array", a_view;
    get_byte_offset, "byteOffset", "a typed array", a_view;
    get_buffer, "buffer", "a typed array", a_view;
    get_buffer_byte_length, "byteLength", "an ArrayBuffer", a_buffer;
    get_detached, "detached", "an ArrayBuffer", a_buffer;
    get_resizable, "resizable", "an ArrayBuffer", a_buffer;
    get_max_byte_length, "maxByteLength", "an ArrayBuffer", a_buffer;
}
