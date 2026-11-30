//! Shared typed refusals: one type, one wire encoding, one immediate-abort slot,
//! and ordered float clamps.
#![allow(unexpected_cfgs)]

#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
use std::fmt;

/// One plain argument of a delivery refusal; floats retain their exact bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Argument {
    Unsigned(u64),
    Float(u32),
    Float64(u64),
    Text(&'static str),
    Signed(i64),
    Owned(String),
    Nested(Box<Refusal>),
    Formats(Vec<u8>),
}

impl From<f32> for Argument {
    fn from(v: f32) -> Self {
        Self::Float(v.to_bits())
    }
}
impl From<f64> for Argument {
    fn from(v: f64) -> Self {
        Self::Float64(v.to_bits())
    }
}
impl From<u8> for Argument {
    fn from(v: u8) -> Self {
        Self::Unsigned(v.into())
    }
}
impl From<u16> for Argument {
    fn from(v: u16) -> Self {
        Self::Unsigned(v.into())
    }
}
impl From<u32> for Argument {
    fn from(v: u32) -> Self {
        Self::Unsigned(v.into())
    }
}
impl From<u64> for Argument {
    fn from(v: u64) -> Self {
        Self::Unsigned(v)
    }
}
impl From<usize> for Argument {
    fn from(v: usize) -> Self {
        Self::Unsigned(v as u64)
    }
}
impl From<i32> for Argument {
    fn from(v: i32) -> Self {
        Self::Signed(v.into())
    }
}
impl From<i64> for Argument {
    fn from(v: i64) -> Self {
        Self::Signed(v)
    }
}
impl From<&'static str> for Argument {
    fn from(v: &'static str) -> Self {
        Self::Text(v)
    }
}
impl From<String> for Argument {
    fn from(v: String) -> Self {
        Self::Owned(v)
    }
}
impl From<Refusal> for Argument {
    fn from(v: Refusal) -> Self {
        Self::Nested(Box::new(v))
    }
}

/// A panic or error payload for a delivery host to decode with the refusal sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub arguments: Vec<Argument>,
}

/// A nested refusal piece: formats its sentence in development, travels as structured
/// data in delivery without linking formatters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    text: String,
    pub data: Refusal,
}

impl Fragment {
    /// Builds a fragment carrying both development text and delivery data.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub fn new(text: String, code: &'static str, arguments: Vec<Argument>) -> Self {
        Self {
            text,
            data: Refusal { code, arguments },
        }
    }

    /// Builds a fragment carrying only delivery data.
    #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
    pub fn delivery(code: &'static str, arguments: Vec<Argument>) -> Self {
        Self {
            data: Refusal { code, arguments },
        }
    }
}

#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
impl fmt::Display for Fragment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<Fragment> for Argument {
    fn from(v: Fragment) -> Self {
        Self::Nested(Box::new(v.data))
    }
}

impl Refusal {
    /// Writes a zero marker, five-byte code and tagged arguments. Refuses a sink
    /// that cannot hold the complete receipt; floats travel as their exact bits.
    pub fn write<E>(&self, mut put: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        put(&[0])?;
        self.write_body(&mut put)
    }

    fn write_body<E>(&self, put: &mut dyn FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        put(self.code.as_bytes())?;
        for argument in &self.arguments {
            match argument {
                Argument::Unsigned(n) => {
                    put(&[1])?;
                    put(&n.to_le_bytes())?;
                }
                Argument::Float(bits) => {
                    put(&[2])?;
                    put(&bits.to_le_bytes())?;
                }
                Argument::Float64(bits) => {
                    put(&[7])?;
                    put(&bits.to_le_bytes())?;
                }
                Argument::Text(text) => {
                    put(&[3])?;
                    put(&(text.len() as u32).to_le_bytes())?;
                    put(text.as_bytes())?;
                }
                Argument::Owned(text) => {
                    put(&[3])?;
                    put(&(text.len() as u32).to_le_bytes())?;
                    put(text.as_bytes())?;
                }
                Argument::Signed(n) => {
                    put(&[4])?;
                    put(&n.to_le_bytes())?;
                }
                Argument::Nested(inner) => {
                    put(&[5])?;
                    inner.write_body(put)?;
                }
                Argument::Formats(formats) => {
                    put(&[6])?;
                    put(&(formats.len() as u32).to_le_bytes())?;
                    put(formats)?;
                }
            }
        }
        Ok(())
    }
}

/// Raises a typed refusal as a panic. Where panics abort at once no hook runs, so
/// the refusal is first written, encoded, to the slot a host reads after the trap
/// ([`raised`]).
pub fn raise_refusal(refusal: Refusal) -> ! {
    #[cfg(all(panic = "immediate-abort", not(exact_render_seed_unwritten)))]
    last::write(&refusal);
    std::panic::panic_any(refusal)
}

/// The refusal an instance raised before it trapped: written just before the trap,
/// after which nothing runs but the host's reads, so it is the instance's last word
/// and not state a running program shares.
#[cfg(panic = "immediate-abort")]
mod last {
    use std::sync::Mutex;

    const CAPACITY: usize = 1024;
    static RAISED: Mutex<([u8; CAPACITY], usize)> = Mutex::new(([0; CAPACITY], 0));

    /// Writes the receipt, or the overflow code `E0002` when it does not fit.
    pub(super) fn write(refusal: &super::Refusal) {
        let Ok(mut slot) = RAISED.lock() else { return };
        let (bytes, len) = &mut *slot;
        *len = 0;
        let written: Result<(), ()> = refusal.write(|chunk| {
            let end = *len + chunk.len();
            bytes.get_mut(*len..end).ok_or(())?.copy_from_slice(chunk);
            *len = end;
            Ok(())
        });
        if written.is_err() {
            bytes[..5].copy_from_slice(b"E0002");
            *len = 5;
        }
    }

    /// Where the receipt is, and its length: zero until a refusal is raised.
    pub fn raised() -> (*const u8, usize) {
        RAISED
            .lock()
            .map_or((std::ptr::null(), 0), |slot| (slot.0.as_ptr(), slot.1))
    }
}
#[cfg(panic = "immediate-abort")]
pub use last::raised;

macro_rules! refusals {
    ($( $vis:vis $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $( #[inline(never)] #[cfg_attr(debug_assertions, track_caller)] $vis fn $name($($arg: $ty),*) -> ! {
            let _ = ($(&$arg),*);
            #[cfg(not(any(exact_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions)))))]
            panic!($message);
            #[cfg(any(exact_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions))))]
            raise_refusal(Refusal { code: $code, arguments: vec![$($arg.into()),*] });
        } )*
    };
}

// The web build reads this declaration to emit the same templates and argument names.
refusals! {
    pub(crate) clamp_f32_bounds(lo: f32, hi: f32) = "E0010": "min > max, or either was NaN. min = {lo:?}, max = {hi:?}";
    pub(crate) clamp_f64_bounds(lo: f64, hi: f64) = "E0011": "min > max, or either was NaN. min = {lo:?}, max = {hi:?}";
    pub column_mismatch(index: u32) = "E1201": "the component at list index {index} has another type; register the matching component list";
    pub column_missing(index: u32) = "E1202": "the entity has no component at list index {index}; insert it before requiring it";
    pub fallback_captured(column: &'static str) = "E1203": "column {column} has a capture; bind its fallback before capturing the store";
    pub fallback_populated(column: &'static str) = "E1204": "column {column} has rows; bind its fallback before inserting rows";
    pub mixed_page() = "E1205": "a mixed fallback page has two backing slices; read its rows with for_each_run";
    pub(crate) index_full(limit: u32) = "E0012": "an ordered index holds at most {limit} entries; keep a collection this large in a paged resource";
}

/// Clamps `x` to `[lo, hi]`, refusing NaN or inverted bounds unconditionally in every profile.
#[inline]
#[cfg_attr(debug_assertions, track_caller)]
#[allow(clippy::manual_clamp)]
pub fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if lo > hi || lo.is_nan() || hi.is_nan() {
        clamp_f32_bounds(lo, hi);
    }
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// Clamps `x` to `[lo, hi]`, refusing NaN or inverted bounds unconditionally in every profile.
#[inline]
#[cfg_attr(debug_assertions, track_caller)]
#[allow(clippy::manual_clamp)]
pub fn clamp_f64(x: f64, lo: f64, hi: f64) -> f64 {
    if lo > hi || lo.is_nan() || hi.is_nan() {
        clamp_f64_bounds(lo, hi);
    }
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}
