//! `DataView`: a record over a buffer's bytes, read and written at any
//! offset in either byte order. It carries a view's hidden parts under
//! its own kind, so no typed array path takes it for one.
use crate::heap::*;
use crate::value::*;

type Run<T> = Result<T, V>;

/// A DataView's kind among the views' hidden kinds.
pub const DATA_VIEW: usize = 99;

unsafe fn arg(args: *mut V, argc: usize, i: usize) -> V {
    if i < argc {
        *args.add(i)
    } else {
        UNDEF
    }
}

impl Vm {
    /// The parts of a DataView: buffer, byte offset and byte length.
    pub unsafe fn data_view(&mut self, v: V) -> Option<(V, usize, usize)> {
        if !is_kind(v, K_OBJ) || *ptr(v) & (crate::typed::F_TYPED << 40) == 0 {
            return None;
        }
        let kind = self.atom(b"\0viewType");
        let (slot, _, _) = self.own(v, kind)?;
        if as_int(*slot) as usize != DATA_VIEW {
            return None;
        }
        let get = |vm: &mut Vm, name: &[u8]| {
            let a = vm.atom(name);
            vm.own(v, a).map(|(s, _, _)| *s)
        };
        let buffer = get(self, b"\0viewBuffer")?;
        let offset = as_int(get(self, b"\0viewOffset")?) as usize;
        let length = as_int(get(self, b"\0viewLength")?) as usize;
        Some((buffer, offset, length))
    }
    /// ToIndex: a non-negative integer, or a RangeError.
    unsafe fn to_index(&mut self, v: V) -> Run<usize> {
        if v == UNDEF {
            return Ok(0);
        }
        let n = self.to_number(v)?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if !(0.0..=9007199254740991.0).contains(&n) {
            return Err(self.type_error("RangeError: an invalid index"));
        }
        Ok(n as usize)
    }
}

/// `new DataView(buffer, byteOffset, byteLength)`.
pub unsafe fn construct(vm: &mut Vm, args: *mut V, argc: usize) -> Run<V> {
    let buffer = arg(args, argc, 0);
    if !vm.is_buffer(buffer) {
        return Err(vm.type_error("a DataView of a value that is not an ArrayBuffer"));
    }
    let offset = vm.to_index(arg(args, argc, 1))?;
    let (_, size) = vm.buffer_bytes(*args).unwrap();
    if offset > size {
        return Err(vm.type_error("RangeError: a DataView offset past its buffer"));
    }
    let length = match arg(args, argc, 2) {
        UNDEF => size - offset,
        n => {
            let n = vm.to_index(n)?;
            if offset + n > size {
                return Err(vm.type_error("RangeError: a DataView length past its buffer"));
            }
            n
        }
    };
    vm.make_room(64)?;
    let proto = vm.collection_proto(b"DataView");
    let shape = vm.root_shape(proto, K_OBJ, 4);
    let o = vm.new_object(shape);
    let buffer = *args;
    for (name, v) in [
        (&b"\0viewBuffer"[..], buffer),
        (b"\0viewOffset", int(offset as i32)),
        (b"\0viewLength", int(length as i32)),
        (b"\0viewType", int(DATA_VIEW as i32)),
    ] {
        let a = vm.atom(name);
        vm.add(o, a, A_HIDDEN, v);
    }
    *ptr(o) |= crate::typed::F_TYPED << 40;
    Ok(o)
}

/// A DataView access's receiver checked, then its index converted, while
/// the receiver is held: the index's conversion may run a program.
unsafe fn index_of(vm: &mut Vm, this: V, at: V, what: &str) -> Run<(V, usize)> {
    if vm.data_view(this).is_none() {
        return Err(vm.type_error(&format!(
            "DataView.prototype.{what} of a value that is not a DataView"
        )));
    }
    vm.scratch.push(this);
    let i = vm.to_index(at);
    let this = vm.scratch.pop().unwrap();
    Ok((this, i?))
}
/// The bytes of a DataView access at index `i`, read after every
/// conversion: a view whose buffer is detached or no longer holds its
/// bytes is a TypeError, an access past the view's end a RangeError.
unsafe fn place(vm: &mut Vm, this: V, i: usize, width: usize) -> Run<*mut u8> {
    let (buffer, offset, length) = vm.data_view(this).unwrap();
    let (base, size) = vm.buffer_bytes(buffer).unwrap();
    if vm.buffer_detached(buffer) || offset + length > size {
        return Err(vm.type_error("a DataView whose buffer is detached or out of bounds"));
    }
    if i + width > length {
        return Err(vm.type_error("RangeError: a DataView access past its end"));
    }
    Ok(base.add(offset + i))
}

macro_rules! accessors {
    ($($get:ident, $set:ident, $width:literal, $t:ty, $name:literal;)*) => {$(
        pub unsafe fn $get(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            let (this, i) = index_of(vm, this, arg(args, argc, 0), concat!("get", $name))?;
            let little = vm.truthy(arg(args, argc, 1));
            let p = place(vm, this, i, $width)?;
            let mut b = [0u8; $width];
            std::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), $width);
            let x = if little { <$t>::from_le_bytes(b) } else { <$t>::from_be_bytes(b) };
            Ok(num(x as f64))
        }
        pub unsafe fn $set(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            let (this, i) = index_of(vm, this, arg(args, argc, 0), concat!("set", $name))?;
            vm.scratch.push(this);
            let n = vm.to_number(arg(args, argc, 1));
            let this = vm.scratch.pop().unwrap();
            let n = n?;
            let little = vm.truthy(arg(args, argc, 2));
            let p = place(vm, this, i, $width)?;
            let x = crate::dataview::cast::<$t>(n);
            let b = if little { x.to_le_bytes() } else { x.to_be_bytes() };
            std::ptr::copy_nonoverlapping(b.as_ptr(), p, $width);
            Ok(UNDEF)
        }
    )*};
}
/// A number's value as an element of type `T`: modular for integers.
pub fn cast<T: FromNumber>(n: f64) -> T {
    T::from_number(n)
}
pub trait FromNumber {
    fn from_number(n: f64) -> Self;
}
macro_rules! integers {
    ($($t:ty),*) => {$(
        impl FromNumber for $t {
            fn from_number(n: f64) -> Self {
                if !n.is_finite() {
                    return 0;
                }
                (n.trunc().rem_euclid(18446744073709551616.0) as u64) as $t
            }
        }
    )*};
}
integers!(i8, u8, i16, u16, i32, u32);
impl FromNumber for f32 {
    fn from_number(n: f64) -> Self {
        n as f32
    }
}
impl FromNumber for f64 {
    fn from_number(n: f64) -> Self {
        n
    }
}
accessors! {
    get_int8, set_int8, 1, i8, "Int8";
    get_uint8, set_uint8, 1, u8, "Uint8";
    get_int16, set_int16, 2, i16, "Int16";
    get_uint16, set_uint16, 2, u16, "Uint16";
    get_int32, set_int32, 4, i32, "Int32";
    get_uint32, set_uint32, 4, u32, "Uint32";
    get_float32, set_float32, 4, f32, "Float32";
    get_float64, set_float64, 8, f64, "Float64";
}

/// The accessors' getters: `buffer`, `byteLength`, `byteOffset`.
macro_rules! parts {
    ($($f:ident, $i:tt;)*) => {$(
        pub unsafe fn $f(vm: &mut Vm, this: V, _: *mut V, _: usize) -> Run<V> {
            match vm.data_view(this) {
                Some(parts) => Ok([parts.0, int(parts.2 as i32), int(parts.1 as i32)][$i]),
                None => Err(vm.type_error("a DataView accessor of a value that is not a DataView")),
            }
        }
    )*};
}
parts! {
    get_buffer, 0;
    get_byte_length, 1;
    get_byte_offset, 2;
}

macro_rules! big_accessors {
    ($($get:ident, $set:ident, $signed:literal, $name:literal;)*) => {$(
        pub unsafe fn $get(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            let (this, i) = index_of(vm, this, arg(args, argc, 0), concat!("get", $name))?;
            let little = vm.truthy(arg(args, argc, 1));
            let p = place(vm, this, i, 8)?;
            let mut b = [0u8; 8];
            std::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), 8);
            let bits = if little { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) };
            vm.make_room(8)?;
            Ok(crate::typed::big_of(vm, bits, $signed))
        }
        pub unsafe fn $set(vm: &mut Vm, this: V, args: *mut V, argc: usize) -> Run<V> {
            let (this, i) = index_of(vm, this, arg(args, argc, 0), concat!("set", $name))?;
            vm.scratch.push(this);
            let x = vm.primitive(arg(args, argc, 1), false);
            let this = vm.scratch.pop().unwrap();
            let x = x?;
            if !crate::bigints::is_big(x) {
                return Err(vm.type_error("a BigInt DataView store of a value that is not a BigInt"));
            }
            let bits = crate::typed::big_bits(vm, x);
            let little = vm.truthy(arg(args, argc, 2));
            let p = place(vm, this, i, 8)?;
            let b = if little { bits.to_le_bytes() } else { bits.to_be_bytes() };
            std::ptr::copy_nonoverlapping(b.as_ptr(), p, 8);
            Ok(UNDEF)
        }
    )*};
}
big_accessors! {
    get_big_int64, set_big_int64, true, "BigInt64";
    get_big_uint64, set_big_uint64, false, "BigUint64";
}
