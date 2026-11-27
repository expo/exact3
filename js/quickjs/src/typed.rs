//! Structural conversion between the declared plan types and native values.
#![allow(unsafe_code)]

use crate::{ffi::Engine, shape_error};
use exact_js_vm_api::{Failure, Shape, Value};
use std::{
    ffi::{c_char, c_int, c_void},
    mem::MaybeUninit,
    ptr, slice, str,
};

#[repr(C, align(16))]
struct Slot([MaybeUninit<u8>; 16]);

unsafe extern "C" {
    fn eq_value_new(
        e: *mut c_void,
        slot: *mut Slot,
        kind: c_int,
        number: f64,
        text: *const c_char,
        len: usize,
    ) -> c_int;
    fn eq_value_free(e: *mut c_void, slot: *const Slot);
    fn eq_value_kind(e: *mut c_void, slot: *const Slot) -> c_int;
    fn eq_value_put(
        e: *mut c_void,
        parent: *const Slot,
        value: *const Slot,
        index: u32,
        key: *const c_char,
        len: usize,
    ) -> c_int;
    fn eq_value_get(
        e: *mut c_void,
        parent: *const Slot,
        value: *mut Slot,
        index: u32,
        key: *const c_char,
        len: usize,
    ) -> c_int;
    fn eq_value_len(e: *mut c_void, slot: *const Slot, len: *mut u32) -> c_int;
    fn eq_value_number(e: *mut c_void, slot: *const Slot) -> f64;
    fn eq_value_text(e: *mut c_void, slot: *const Slot, len: *mut usize) -> *const u8;
    fn eq_value_text_free(e: *mut c_void, text: *const u8);
    fn eq_value_dispatch(e: *mut c_void, message: *const Slot, answer: *mut Slot) -> c_int;
}

#[repr(i32)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Undefined = 0,
    Null = 1,
    Bool = 2,
    Number = 3,
    Text = 4,
    List = 5,
    Record = 6,
    Other = 7,
}
enum Key<'a> {
    Index(u32),
    Field(&'a str),
}
impl Key<'_> {
    fn native(&self) -> (u32, *const c_char, usize) {
        match self {
            Self::Index(i) => (*i, ptr::null(), 0),
            Self::Field(name) => (0, name.as_ptr().cast(), name.len()),
        }
    }
}

pub(crate) struct Native<'e> {
    engine: &'e Engine,
    slot: Slot,
}
impl Drop for Native<'_> {
    fn drop(&mut self) {
        // SAFETY: every constructed Native owns one value in this engine.
        unsafe { eq_value_free(self.engine.0.as_ptr(), &self.slot) }
    }
}

impl<'e> Native<'e> {
    fn create(
        engine: &'e Engine,
        write: impl FnOnce(*mut c_void, *mut Slot) -> i32,
    ) -> Result<Self, Failure> {
        let mut slot = Slot([MaybeUninit::uninit(); 16]);
        if write(engine.0.as_ptr(), &mut slot) < 0 {
            Err(engine.error())
        } else {
            Ok(Self { engine, slot })
        }
    }

    fn new(engine: &'e Engine, kind: Kind, number: f64, text: &str) -> Result<Self, Failure> {
        // SAFETY: the string and initialized output slot last for this call.
        Self::create(engine, |e, out| unsafe {
            eq_value_new(
                e,
                out,
                kind as i32,
                number,
                text.as_ptr().cast(),
                text.len(),
            )
        })
    }
    fn scalar(engine: &'e Engine, kind: Kind, value: f64) -> Result<Self, Failure> {
        Self::new(engine, kind, value, "")
    }
    fn string(engine: &'e Engine, value: &str) -> Result<Self, Failure> {
        Self::new(engine, Kind::Text, 0., value)
    }
    fn put(&self, key: Key<'_>, value: &Self) -> Result<(), Failure> {
        let (index, key, len) = key.native();
        // SAFETY: both slots own values in this runtime, and the key is borrowed.
        if unsafe {
            eq_value_put(
                self.engine.0.as_ptr(),
                &self.slot,
                &value.slot,
                index,
                key,
                len,
            )
        } < 0
        {
            Err(self.engine.error())
        } else {
            Ok(())
        }
    }
    fn get(&self, key: Key<'_>) -> Result<Self, Failure> {
        let (index, key, len) = key.native();
        let mut slot = Slot([MaybeUninit::uninit(); 16]);
        // SAFETY: the property lookup initializes the slot only on success.
        match unsafe {
            eq_value_get(
                self.engine.0.as_ptr(),
                &self.slot,
                &mut slot,
                index,
                key,
                len,
            )
        } {
            n if n < 0 => Err(self.engine.error()),
            0 => Err(shape_error("missing own data property")),
            _ => Ok(Self {
                engine: self.engine,
                slot,
            }),
        }
    }
    pub(crate) fn at(&self, index: u32) -> Result<Self, Failure> {
        self.get(Key::Index(index))
    }
    pub(crate) fn len(&self) -> Result<u32, Failure> {
        let mut len = 0;
        // SAFETY: the caller has checked the slot is an array or record.
        if unsafe { eq_value_len(self.engine.0.as_ptr(), &self.slot, &mut len) } < 0 {
            Err(self.engine.error())
        } else {
            Ok(len)
        }
    }
    fn kind(&self) -> Kind {
        // SAFETY: the live slot is read without transferring ownership.
        match unsafe { eq_value_kind(self.engine.0.as_ptr(), &self.slot) } {
            0 => Kind::Undefined,
            1 => Kind::Null,
            2 => Kind::Bool,
            3 => Kind::Number,
            4 => Kind::Text,
            5 => Kind::List,
            6 => Kind::Record,
            7 => Kind::Other,
            _ => unreachable!("unknown native value tag"),
        }
    }
    pub(crate) fn number(&self) -> f64 {
        debug_assert!(matches!(self.kind(), Kind::Number | Kind::Bool));
        // SAFETY: the slot holds one of the numeric or boolean tags.
        unsafe { eq_value_number(self.engine.0.as_ptr(), &self.slot) }
    }
    pub(crate) fn text<T>(&self, copy: impl FnOnce(&str) -> T) -> Result<T, Failure> {
        let mut len = 0;
        let e = self.engine.0.as_ptr();
        // SAFETY: QuickJS pins this counted string until we release it.
        unsafe {
            let bytes = eq_value_text(e, &self.slot, &mut len);
            if bytes.is_null() {
                return Err(self.engine.error());
            }
            let text = str::from_utf8(slice::from_raw_parts(bytes, len))
                .map_err(|_| shape_error("string contains a lone surrogate"));
            let result = text.map(copy);
            eq_value_text_free(e, bytes);
            result
        }
    }
    fn dispatch(&self) -> Result<Self, Failure> {
        // SAFETY: the door reads the message and returns an owned value.
        Self::create(self.engine, |e, out| unsafe {
            eq_value_dispatch(e, &self.slot, out)
        })
    }
    pub(crate) fn import(
        engine: &'e Engine,
        value: &Value,
        shape: &Shape,
        depth: u32,
    ) -> Result<Self, Failure> {
        #[cfg(test)]
        engine.2.set(engine.2.get() + 1);
        if depth > 64 {
            return Err(shape_error("value nests deeper than 64"));
        }
        match (value, shape) {
            (Value::Number(n), Shape::Number) if n.is_finite() => {
                Self::scalar(engine, Kind::Number, *n)
            }
            (Value::Bool(b), Shape::Bool) => Self::scalar(engine, Kind::Bool, u8::from(*b).into()),
            (v, Shape::String) if v.is_str() => Self::string(engine, v.text()),
            (Value::Unit, Shape::Unit) | (Value::Option(None), Shape::Option(_)) => {
                Self::scalar(engine, Kind::Null, 0.)
            }
            (Value::Option(Some(v)), Shape::Option(inner)) => {
                Self::import(engine, v, inner, depth + 1)
            }
            (Value::List(items), Shape::List(inner)) => {
                let array = Self::scalar(engine, Kind::List, 0.)?;
                for (i, item) in items.iter().enumerate() {
                    let i = u32::try_from(i).map_err(|_| shape_error("array is too long"))?;
                    array.put(
                        Key::Index(i),
                        &Self::import(engine, item, inner, depth + 1)?,
                    )?;
                }
                Ok(array)
            }
            (Value::Record(values), Shape::Record(fields)) if values.len() == fields.len() => {
                let object = Self::scalar(engine, Kind::Record, 0.)?;
                for (v, (name, shape)) in values.iter().zip(fields) {
                    object.put(
                        Key::Field(name),
                        &Self::import(engine, v, shape, depth + 1)?,
                    )?;
                }
                Ok(object)
            }
            _ => Err(shape_error("value does not match declared argument shape")),
        }
    }

    pub(crate) fn export(&self, shape: &Shape, depth: u32) -> Result<Value, Failure> {
        #[cfg(test)]
        self.engine.2.set(self.engine.2.get() + 1);
        if depth > 64 {
            return Err(shape_error("value nests deeper than 64"));
        }
        let kind = self.kind();
        let nil = matches!(kind, Kind::Null | Kind::Undefined);
        match shape {
            Shape::Unit if nil => Ok(Value::Unit),
            Shape::Option(_) if nil => Ok(Value::NONE),
            Shape::Option(shape) => self.export(shape, depth + 1).map(Value::some),
            Shape::Number if kind == Kind::Number && self.number().is_finite() => {
                Ok(Value::Number(self.number()))
            }
            Shape::Bool if kind == Kind::Bool => Ok(Value::Bool(self.number() != 0.)),
            Shape::String if kind == Kind::Text => self.text(|s| Value::str(s)),
            Shape::List(element) if kind == Kind::List => (0..self.len()?)
                .map(|i| self.at(i)?.export(element, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::list),
            Shape::Record(fields)
                if kind == Kind::Record && self.len()? as usize == fields.len() =>
            {
                fields
                    .iter()
                    .map(|(key, field)| self.get(Key::Field(key))?.export(field, depth + 1))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Value::record)
            }
            _ => Err(shape_error("value does not match declared answer shape")),
        }
    }
}

impl Engine {
    pub(crate) fn start_typed(
        &self,
        id: u64,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
    ) -> Result<String, Failure> {
        let msg = Native::scalar(self, Kind::List, 0.)?;
        let args_list = Native::scalar(self, Kind::List, 0.)?;
        for (i, (v, s)) in args.iter().zip(shapes).enumerate() {
            let i = u32::try_from(i).map_err(|_| shape_error("too many arguments"))?;
            args_list.put(Key::Index(i), &Native::import(self, v, s, 0)?)?;
        }
        for (i, item) in [
            Native::string(self, "start")?,
            Native::scalar(self, Kind::Number, id as f64)?,
            Native::string(self, export)?,
            args_list,
        ]
        .iter()
        .enumerate()
        {
            msg.put(Key::Index(i as u32), item)?;
        }
        msg.dispatch()?.text(str::to_owned)
    }
    pub(crate) fn ready(&self) -> Result<Native<'_>, Failure> {
        let msg = Native::scalar(self, Kind::List, 0.)?;
        msg.put(Key::Index(0), &Native::string(self, "answers")?)?;
        msg.dispatch()
    }
}
