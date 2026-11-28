//! Values kept apart from their keys (LLP 1172.026.004.002.002 §2.1 to §2.5, §2.7). A flush
//! writes each value of `APART` bytes or more that it takes from the frozen log to the value
//! stream's file, and its row holds a 20-byte pointer in place of the value. Every later job
//! moves a pointer as a row and never reads or writes the value. A read makes one positioned
//! read of each value it returns and compares the value's CRC-32C with its pointer's.
//!
//! A value file's referenced bytes are the lengths its listed pointers name. A flush adds a
//! pointer's length when it publishes the row, and a job that drops a version holding a
//! pointer subtracts it when it publishes the drop: a merge stopped at a slice boundary
//! counts only the keys at or before the boundary that root publishes.
use super::write::{Appends, Cause};
use super::{Parts, RunFiles};
use crate::format::{checksum, damage, file_error, UNIT};
use exact_store_api::Refusal;
use exact_store_files::FileLayer;

/// A value at least this long goes to a value file at flush: format 1's block size. It is a
/// constant of the writer, not of the format: a reader reads each row's kind.
pub(crate) const APART: usize = 4096;

/// Where a value kept apart lies: its value file, offset and length, and its CRC-32C.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pointer {
    pub(crate) file: u32,
    pub(crate) offset: u64,
    pub(crate) length: u32,
    pub(crate) checksum: u32,
}

impl Pointer {
    pub(crate) fn encode(self) -> Vec<u8> {
        let mut b = Vec::with_capacity(crate::run::POINTER);
        b.extend(self.file.to_le_bytes());
        b.extend(self.offset.to_le_bytes());
        b.extend(self.length.to_le_bytes());
        b.extend(self.checksum.to_le_bytes());
        b
    }

    pub(crate) fn decode(b: &[u8]) -> Result<Self, Refusal> {
        let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"));
        if b.len() != crate::run::POINTER {
            return Err(damage("a pointer is not 20 bytes"));
        }
        Ok(Self {
            file: word(0),
            offset: u64::from_le_bytes(b[4..12].try_into().expect("8 bytes")),
            length: word(12),
            checksum: word(16),
        })
    }

    /// The value file's bit in a part's set.
    pub(crate) fn bit(self) -> u64 {
        1 << (self.file % 64)
    }
}

/// A change a job makes to a value file's referenced bytes at a key: the length of a
/// pointer it wrote, or less that of one it dropped.
pub(crate) struct Change {
    pub(crate) key: Vec<u8>,
    pub(crate) file: u32,
    pub(crate) bytes: i64,
}

/// A row's form, as a job reads it: from the frozen log, whose value the flush decides; or
/// from a part, inline or a pointer, which every job keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Log,
    Inline,
    Pointer,
}

impl Parts {
    /// The value's form in the row a job writes: a value from the frozen log `APART` bytes
    /// or longer is appended to the value stream, and its pointer stands in its place.
    pub(crate) fn apart<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        out: &mut Appends,
        key: &[u8],
        value: Option<Vec<u8>>,
        form: Form,
        changes: &mut Vec<Change>,
    ) -> Result<(Option<Vec<u8>>, bool), Refusal> {
        let Some(value) = value else {
            return Ok((None, false));
        };
        #[cfg(any(test, feature = "observe"))]
        let never = self.seed == super::Seed::NeverApart;
        #[cfg(not(any(test, feature = "observe")))]
        let never = false;
        if form != Form::Log || value.len() < APART || never {
            return Ok((Some(value), form == Form::Pointer));
        }
        let apart = out.apart.as_mut().expect("a flush writes values apart");
        let (file, offset) = apart.append(files, &value, Cause::Value)?;
        let pointer = Pointer {
            file,
            offset,
            length: u32::try_from(value.len()).map_err(|_| Refusal::Full)?,
            checksum: checksum(&[&value]),
        };
        changes.push(Change {
            key: key.to_vec(),
            file,
            bytes: i64::from(pointer.length),
        });
        Ok((Some(pointer.encode()), true))
    }

    /// Applies a job's changes to value files' referenced bytes, at keys at or before
    /// `through`, the last key the published root holds; all of them where it is `None`.
    pub(crate) fn account(
        &mut self,
        changes: &[Change],
        through: Option<&[u8]>,
    ) -> Result<(), Refusal> {
        #[cfg(any(test, feature = "observe"))]
        let through = through.filter(|_| self.seed != super::Seed::DropsAsMet);
        for change in changes {
            if through.is_some_and(|last| change.key.as_slice() > last) {
                continue;
            }
            // A pointer into a staged spare takes it into the run files.
            self.take_staged(&[(change.file, 0)], super::spare::VALUES);
            let file = self.files.get_mut(&change.file).filter(|f| f.values);
            let file = file.ok_or_else(|| damage("a pointer names a run file not of values"))?;
            file.referenced = (file.referenced.checked_add_signed(change.bytes))
                .ok_or_else(|| damage("a value file's referenced bytes fall below zero"))?;
        }
        Ok(())
    }

    /// The value `pointer` names: one positioned read of its length, its checksum compared
    /// before it is returned. The file is a listed value file, checked at its first read,
    /// and the range lies past its header unit and within its published end.
    pub(crate) fn value(
        &self,
        files: &mut (impl FileLayer + RunFiles),
        pointer: &[u8],
    ) -> Result<Vec<u8>, Refusal> {
        let p = Pointer::decode(pointer)?;
        let named = self.files.get(&p.file).filter(|f| f.values);
        let named = named.ok_or_else(|| damage("a pointer names no listed value file"))?;
        let end = p.offset.checked_add(p.length.into());
        if p.offset < UNIT || end.is_none_or(|end| end > named.end) {
            return Err(damage(
                "a pointer names bytes past its value file's published end",
            ));
        }
        self.check(files, p.file, Some(true))?;
        let mut value = vec![0; p.length as usize];
        files
            .read(p.file, p.offset, &mut value)
            .map_err(file_error)?;
        self.count_read(2);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::UncheckedValues {
            return Ok(value);
        }
        if checksum(&[&value]) != p.checksum {
            return Err(damage("a value fails its pointer's checksum"));
        }
        Ok(value)
    }
}
