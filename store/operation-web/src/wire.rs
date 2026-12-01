use exact_operation::Value;

pub(super) const WORD_BYTES: usize = 16;
const _: () = assert!(core::mem::size_of::<Wire>() == WORD_BYTES);

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Wire {
    tag: u32,
    len: u32,
    bits: u64,
}

impl Wire {
    pub(super) const INVALID: Self = Self {
        tag: 0,
        len: 0,
        bits: 0,
    };

    pub(super) fn from_bytes(bytes: &[u8; WORD_BYTES]) -> Self {
        Self {
            tag: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            len: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            bits: u64::from_le_bytes(bytes[8..].try_into().unwrap()),
        }
    }

    pub(super) fn from_value(value: Value<'_>) -> Self {
        let (tag, len, bits) = match value {
            Value::Text(text) => (1, text.len() as u32, text.as_ptr() as u64),
            Value::Int(value) => (2, 0, value as u64),
            Value::Bool(value) => (3, 0, u64::from(value)),
        };
        Self { tag, len, bits }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn field_text_len(self) -> Option<usize> {
        (self.tag == 1 && self.bits == 0).then_some(self.len as usize)
    }

    pub(super) fn value(self, pool: &[u8]) -> Option<Value<'_>> {
        Some(match self.tag {
            1 => {
                let start = usize::try_from(self.bits).ok()?;
                let bytes = pool.get(start..)?.get(..self.len as usize)?;
                Value::Text(core::str::from_utf8(bytes).ok()?)
            }
            2 if self.len == 0 => Value::Int(self.bits as i64),
            3 if self.len == 0 && self.bits <= 1 => Value::Bool(self.bits != 0),
            _ => return None,
        })
    }
}

#[cfg(test)]
#[path = "../tests/abi/wire.rs"]
mod tests;
