use super::{
    limit, Fields, Kind, Limit, Params, Type, MAX_FIELDS, MAX_INSTRUCTIONS, MAX_LITERAL_BYTES,
    MAX_PARAMS,
};
use alloc::vec::Vec;
use core::mem::size_of;

const _: () = {
    assert!(MAX_INSTRUCTIONS <= u16::MAX as usize);
    assert!(MAX_PARAMS <= u8::MAX as usize);
    assert!(MAX_FIELDS <= u8::MAX as usize);
    assert!(MAX_LITERAL_BYTES <= u16::MAX as usize);
};

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, count: usize) -> Result<&'a [u8], Kind> {
        let (part, rest) = self.0.split_at_checked(count).ok_or(Kind::Encoding)?;
        self.0 = rest;
        Ok(part)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Kind> {
        self.take(N)?.try_into().map_err(|_| Kind::Encoding)
    }

    pub(super) fn u8(&mut self) -> Result<u8, Kind> {
        let (byte, rest) = self.0.split_first().ok_or(Kind::Encoding)?;
        self.0 = rest;
        Ok(*byte)
    }

    pub(super) fn u16(&mut self) -> Result<u16, Kind> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32, Kind> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(super) fn u64(&mut self) -> Result<u64, Kind> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub(super) fn i64(&mut self) -> Result<i64, Kind> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    pub(super) fn bool(&mut self) -> Result<bool, Kind> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Kind::Encoding),
        }
    }

    pub(super) fn text16(&mut self) -> Result<&'a str, Kind> {
        let count = usize::from(self.u16()?);
        limit(Limit::LiteralBytes, count, MAX_LITERAL_BYTES)?;
        core::str::from_utf8(self.take(count)?).map_err(|_| Kind::Encoding)
    }

    pub(super) fn types8(&mut self) -> Result<Params, Kind> {
        let count = usize::from(self.u8().map_err(|_| Kind::Header)?);
        limit(Limit::Params, count, MAX_PARAMS)?;
        let mut types = [Type::Bool; MAX_PARAMS];
        for ty in &mut types[..count] {
            *ty = Type::read(self).map_err(|_| Kind::Header)?;
        }
        Ok(Params { types, count })
    }

    pub(super) fn fields8(&mut self) -> Result<Fields<'a>, Kind> {
        let count = usize::from(self.u8()?);
        limit(Limit::Fields, count, MAX_FIELDS)?;
        Ok(Fields::encoded(self.take(count * size_of::<u32>())?))
    }
}

pub(super) struct Writer(pub(super) Vec<u8>);

impl Writer {
    pub(super) fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    pub(super) fn u16(&mut self, value: u16) {
        self.0.extend(value.to_le_bytes());
    }

    pub(super) fn u32(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }

    pub(super) fn u64(&mut self, value: u64) {
        self.0.extend(value.to_le_bytes());
    }

    pub(super) fn i64(&mut self, value: i64) {
        self.0.extend(value.to_le_bytes());
    }

    pub(super) fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    pub(super) fn text16(&mut self, text: &str) {
        self.u16(text.len() as u16);
        self.0.extend_from_slice(text.as_bytes());
    }

    pub(super) fn types8(&mut self, params: &[Type]) {
        self.u8(params.len() as u8);
        for ty in params {
            ty.write(self);
        }
    }

    pub(super) fn fields8(&mut self, fields: Fields<'_>) {
        self.u8(fields.len() as u8);
        for field in fields.iter() {
            self.u32(field);
        }
    }
}
