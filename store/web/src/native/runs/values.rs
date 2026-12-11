//! Values kept apart from their keys (LLP 1172.026.004.002.002 §2.1 to §2.5, §2.7). A flush
//! writes each value of `APART` bytes or more that it takes from the frozen log to the value
//! stream's file, and its row holds a 20-byte pointer in place of the value. Every later job
//! moves a pointer as a row and never reads or writes the value. A get makes one positioned
//! read of its value; a gather makes one of each run of its window's values that lie end to
//! end in one value file, straight into the values it answers, and a range one of each run
//! whose values lie at most `GAP_BYTES` apart, reading the gaps. Each value's CRC-32C is
//! compared with its pointer's before it is returned.
//!
//! A value file's referenced bytes are the lengths its listed pointers name. A flush adds a
//! pointer's length when it publishes the row, and a job that drops a version holding a
//! pointer subtracts it when it publishes the drop: a merge stopped at a slice boundary
//! counts only the keys at or before the boundary that root publishes.
use super::write::{Appends, Cause};
use super::{Parts, RunFile, RunFiles};
use crate::format::{checksum, damage, file_error, UNIT};
use exact_store_api::{Refusal, MAX_BATCH_BYTES};
use exact_store_files::FileLayer;
use std::collections::BTreeMap;

/// A value at least this long goes to a value file at flush: inline, every merge that meets
/// it rewrites it, and below it a value shares its block with three or more neighbours. It
/// is a constant of the writer, not of the format: a reader reads each row's kind.
pub(crate) const APART: usize = 1024;

#[cfg(feature = "observe")]
thread_local! {
    /// The length from which this thread's writers put a value apart, for a check's layout
    /// the format admits and this writer does not write; zero leaves `APART`.
    static WRITES_APART_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Puts values of `bytes` or more apart in what this thread's writers flush; zero restores
/// `APART`.
#[cfg(feature = "observe")]
pub fn write_apart_at(bytes: usize) {
    WRITES_APART_AT.set(bytes);
}

/// The most rows a gather reads its values apart together, and the most bytes of values and
/// inline rows a range or a gather holds: a value longer than that is read alone (LLP
/// 1172.026.004.002.004 §6). A range's first window holds `WINDOW_ROWS` rows and
/// `FIRST_BYTES`, and each next window doubles both, up to `RANGE_ROWS` and `WINDOW_BYTES`
/// (LLP 1172.026.004.002.002 §2.5).
pub(crate) const WINDOW_ROWS: usize = 64;
pub(crate) const WINDOW_BYTES: u64 = 1 << 20;
pub(crate) const FIRST_BYTES: u64 = 64 << 10;
/// A range of more than `WINDOW_ROWS` rows begins with a window this small.
pub(crate) const EARLY_ROWS: usize = 16;
pub(crate) const EARLY_BYTES: u64 = 16 << 10;
/// A range joins the reads of two values with at most this many bytes between them, read and
/// discarded, while the window's values apart and the gaps it reads total at most a quarter
/// more than the window's bytes.
const GAP_BYTES: u64 = 4096;
pub(crate) const RANGE_ROWS: usize = 4096;
/// The most values apart a range's window holds: as many as `WINDOW_BYTES` holds at `APART`
/// bytes each, whatever the length of each, so a window plans at most this many reads.
pub(crate) const RANGE_APART: usize = (WINDOW_BYTES / APART as u64) as usize;

/// The most extents one advice call names.
const ADVICE_EXTENTS: usize = 64;

/// The bytes a pointer adds to the window. A malformed pointer is refused at its row.
pub(crate) fn value_bytes(pointer: &[u8]) -> u64 {
    Pointer::decode(pointer).map_or(0, |p| u64::from(p.length))
}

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
        #[cfg(any(test, feature = "observe"))]
        let apart = [APART, 4096][usize::from(self.seed == super::Seed::ApartAt4096)];
        #[cfg(feature = "observe")]
        let apart = match WRITES_APART_AT.get() {
            0 => apart,
            at => at,
        };
        #[cfg(not(any(test, feature = "observe")))]
        let apart = APART;
        if form != Form::Log || value.len() < apart || never {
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

    /// The values `pointers` name, in order, after the host was asked to read them all ahead
    /// where there are two or more. Each extent of values end to end is read with one
    /// positioned read into the buffers it answers, and nothing else holds its bytes. Each
    /// value's checksum is then compared in order, and the first value that fails answers:
    /// one of an extent the host refused answers that refusal; one of an extent that read
    /// short, or with no extent, is read alone, so a refusal names that value.
    pub(crate) fn values(
        &self,
        files: &mut (impl FileLayer + RunFiles),
        pointers: &[&[u8]],
        multiple: bool,
    ) -> Result<Vec<Vec<u8>>, Refusal> {
        let gather = self.plan_reads(pointers, None);
        let late = self.advice_late();
        if !late {
            self.advise(files, &gather.extents, multiple);
        }
        // Each extent's members in file order, and whether its read was whole.
        let mut members: Vec<(usize, u64, usize)> = (gather.places.iter().enumerate())
            .filter_map(|(at, place)| place.map(|(extent, within)| (extent, within, at)))
            .collect();
        members.sort_unstable();
        let mut values: Vec<Vec<u8>> = vec![Vec::new(); pointers.len()];
        let mut outcomes = Vec::with_capacity(gather.extents.len());
        for (extent, &(file, offset, length)) in gather.extents.iter().enumerate() {
            let first = members.partition_point(|m| m.0 < extent);
            let last = members.partition_point(|m| m.0 <= extent);
            let read = self.check(files, file, Some(true)).and_then(|()| {
                for m in &members[first..last] {
                    values[m.2] = vec![0; value_bytes(pointers[m.2]) as usize];
                }
                let mut slots: Vec<Option<&mut [u8]>> =
                    values.iter_mut().map(|v| Some(v.as_mut_slice())).collect();
                let mut outs: Vec<&mut [u8]> = members[first..last]
                    .iter()
                    .filter_map(|m| slots[m.2].take())
                    .collect();
                match files.read_into(file, offset, &mut outs) {
                    Ok(()) => Ok(Outcome::Whole),
                    // A run reads short: each of its values is read alone, so the refusal
                    // is that value's. A value alone that reads short is refused as a get
                    // refuses it, at its turn among the requests.
                    Err(exact_store_files::Refusal::ShortRead) if last - first > 1 => {
                        Ok(Outcome::Short)
                    }
                    Err(exact_store_files::Refusal::ShortRead) => Ok(Outcome::Refused),
                    Err(error) => Err(file_error(error)),
                }
            });
            #[cfg(any(test, feature = "observe"))]
            let read = match (self.seed, read) {
                (super::Seed::RetriesRefused, Err(_)) => Ok(Outcome::Short),
                (super::Seed::TrustsShort, Ok(Outcome::Short)) => Ok(Outcome::Whole),
                (super::Seed::ShortAtOnce, Ok(Outcome::Refused)) => {
                    Err(file_error(exact_store_files::Refusal::ShortRead))
                }
                (_, read) => read,
            };
            // A refused read is answered at once: no later run is read.
            let outcome = read?;
            if outcome == Outcome::Whole {
                self.read.set(self.read.get() + length);
            }
            outcomes.push(outcome);
        }
        if late {
            self.advise(files, &gather.extents, multiple);
        }
        for (at, pointer) in pointers.iter().enumerate() {
            let Some((extent, _)) = gather.places[at] else {
                values[at] = self.value(files, pointer)?;
                continue;
            };
            match outcomes[extent] {
                Outcome::Whole => {}
                Outcome::Short => {
                    // The answer's partial bytes are freed before the value is read alone.
                    values[at] = Vec::new();
                    values[at] = self.value(files, pointer)?;
                    continue;
                }
                Outcome::Refused => return Err(file_error(exact_store_files::Refusal::ShortRead)),
            }
            self.count_read(2);
            self.check_value(&values[at], Pointer::decode(pointer)?.checksum)?;
            #[cfg(any(test, feature = "observe"))]
            if self.seed == super::Seed::ChangesReadValue {
                values[at][0] ^= 1;
            }
        }
        Ok(values)
    }

    pub(crate) fn advice_late(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        {
            self.seed == super::Seed::ReadsBeforeAdvising
        }
        #[cfg(not(any(test, feature = "observe")))]
        false
    }

    /// The reads of a window's values over this store's files: a range's, whose window
    /// holds at most `window` bytes, joined across gaps while its values and gaps total at
    /// most a quarter more than that; a gather's, where `window` is `None`, end to end only.
    pub(crate) fn plan_reads(&self, pointers: &[&[u8]], window: Option<u64>) -> Gather {
        let joins = match window {
            Some(window) => Joins {
                joined: true,
                gap: GAP_BYTES,
                total: window + window / 4,
            },
            None => Joins {
                joined: true,
                gap: 0,
                total: 0,
            },
        };
        #[cfg(any(test, feature = "observe"))]
        let joins = match self.seed {
            super::Seed::ValuesReadAlone => Joins {
                joined: false,
                ..joins
            },
            super::Seed::NoGaps => Joins { gap: 0, ..joins },
            super::Seed::GapsUncharged => Joins {
                total: u64::MAX,
                ..joins
            },
            _ => joins,
        };
        Gather::planned(&self.files, pointers, joins)
    }

    /// Asks the host to read ahead each extent of a window's reads, where it reads two or
    /// more values, in calls of at most `ADVICE_EXTENTS`.
    pub(crate) fn advise(
        &self,
        files: &mut (impl FileLayer + RunFiles),
        extents: &[(u32, u64, u64)],
        multiple: bool,
    ) {
        if !multiple || extents.is_empty() {
            return;
        }
        for extents in extents.chunks(ADVICE_EXTENTS) {
            let _ = files.advise(extents);
            #[cfg(any(test, feature = "observe"))]
            {
                let mut counts = self.counts.get();
                counts.advised[0] += 1;
                counts.advised[1] += extents.len() as u64;
                self.counts.set(counts);
            }
        }
    }

    /// The value of the `at`th pointer of `gather`'s window, `pointer`, its checksum compared
    /// before it is returned: lent from its extent, which one positioned read takes at its
    /// first value. A value alone in its extent, or without one, is read as `value` reads it.
    /// An extent that reads short is not read again in the window: each of its values is
    /// then read alone, so a refusal names that value; any other failure is answered.
    pub(crate) fn resolve<'g>(
        &self,
        files: &mut (impl FileLayer + RunFiles),
        gather: &'g mut Gather,
        at: usize,
        pointer: &[u8],
    ) -> Result<Got<'g>, Refusal> {
        gather.free_spent();
        let Some((extent, within)) = gather.places[at] else {
            return self.value(files, pointer).map(Got::Owned);
        };
        if gather.count[extent] == 1 || matches!(gather.read[extent], Extent::Short) {
            return self.value(files, pointer).map(Got::Owned);
        }
        let p = Pointer::decode(pointer)?;
        let (file, offset, length) = gather.extents[extent];
        if matches!(gather.read[extent], Extent::Unread) {
            self.check(files, file, Some(true))?;
            let mut bytes = vec![0; length as usize];
            let read = files.read(file, offset, &mut bytes);
            #[cfg(any(test, feature = "observe"))]
            let read = match (self.seed, read) {
                (super::Seed::RetriesRefused, Err(exact_store_files::Refusal::Host(_))) => {
                    Err(exact_store_files::Refusal::ShortRead)
                }
                (super::Seed::TrustsShort, Err(exact_store_files::Refusal::ShortRead)) => Ok(()),
                (_, read) => read,
            };
            match read {
                Ok(()) => {}
                Err(exact_store_files::Refusal::ShortRead) => {
                    gather.read[extent] = Extent::Short;
                    // The failed read is freed before its first value is read alone.
                    drop(bytes);
                    return self.value(files, pointer).map(Got::Owned);
                }
                Err(error) => return Err(file_error(error)),
            }
            self.read.set(self.read.get() + length);
            gather.read[extent] = Extent::Read(bytes);
        }
        gather.left[extent] -= 1;
        if gather.left[extent] == 0 {
            gather.spent = Some(extent);
        }
        let Extent::Read(bytes) = &gather.read[extent] else {
            return Err(damage("a value's extent was freed before it was read"));
        };
        let value = &bytes[within as usize..][..p.length as usize];
        self.count_read(2);
        self.check_value(value, p.checksum)?;
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::ChangesReadValue {
            let mut value = value.to_vec();
            value[0] ^= 1;
            return Ok(Got::Owned(value));
        }
        Ok(Got::Lent(value))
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
        self.check_value_range(p)?;
        self.check(files, p.file, Some(true))?;
        let mut value = vec![0; p.length as usize];
        files
            .read(p.file, p.offset, &mut value)
            .map_err(file_error)?;
        self.read.set(self.read.get() + u64::from(p.length));
        self.count_read(2);
        self.check_value(&value, p.checksum)?;
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::ChangesReadValue {
            value[0] ^= 1;
        }
        Ok(value)
    }

    pub(crate) fn check_value_range(&self, p: Pointer) -> Result<(), Refusal> {
        check_value_range(&self.files, p)
    }

    pub(crate) fn check_value(&self, value: &[u8], expected: u32) -> Result<(), Refusal> {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::UncheckedValues {
            return Ok(());
        }
        if checksum(&[value]) != expected {
            return Err(damage("a value fails its pointer's checksum"));
        }
        Ok(())
    }
}

/// A window's reads of values kept apart: each extent of a value file, in file and offset
/// order, one positioned read takes; where each pointer's value lies among them; and the
/// extents read so far, and the values of each not yet taken. Values that lie end to end in
/// one file share an extent, as do a range's values across the gaps it joins; a window's
/// bounds bound its extents. A pointer that does not decode, or names bytes outside a listed
/// value file, has no extent, and its own read refuses it.
#[derive(Default)]
pub(crate) struct Gather {
    pub(crate) extents: Vec<(u32, u64, u64)>,
    places: Vec<Option<(usize, u64)>>,
    read: Vec<Extent>,
    /// The values each extent holds, and of them those not yet returned.
    count: Vec<usize>,
    left: Vec<usize>,
    /// The extent whose last value was lent, freed at the next call.
    spent: Option<usize>,
}

/// How a gather's read of a run ended: whole; short, its values then read alone; or, for a
/// value alone, short and refused at its turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Whole,
    Short,
    Refused,
}

/// An extent's bytes: not yet read, read, read short, or freed once its values are taken.
#[derive(Clone, Default)]
enum Extent {
    #[default]
    Unread,
    Read(Vec<u8>),
    Short,
    Spent,
}

/// A value as a window answers it: lent from its extent, or read alone.
pub(crate) enum Got<'g> {
    Lent(&'g [u8]),
    Owned(Vec<u8>),
}

impl Got<'_> {
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Lent(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}

/// How a window's reads are joined, where they are: across gaps of at most `gap` bytes while
/// its values and the gaps read total at most `total`.
#[derive(Clone, Copy)]
pub(crate) struct Joins {
    joined: bool,
    gap: u64,
    total: u64,
}

impl Gather {
    /// Frees the extent whose last value was lent, once the visitor has returned.
    pub(crate) fn free_spent(&mut self) {
        if let Some(spent) = self.spent.take() {
            self.read[spent] = Extent::Spent;
        }
    }

    #[cfg(test)]
    pub(crate) fn plan(files: &BTreeMap<u32, RunFile>, pointers: &[&[u8]]) -> Self {
        let joins = Joins {
            joined: true,
            gap: 0,
            total: 0,
        };
        Self::planned(files, pointers, joins)
    }

    fn planned(files: &BTreeMap<u32, RunFile>, pointers: &[&[u8]], joins: Joins) -> Self {
        let mut order: Vec<(Pointer, usize)> = (pointers.iter().enumerate())
            .filter_map(|(at, pointer)| Some((Pointer::decode(pointer).ok()?, at)))
            .filter(|&(p, _)| check_value_range(files, p).is_ok())
            .collect();
        order.sort_unstable_by_key(|&(p, at)| (p.file, p.offset, at));
        let mut gather = Self {
            places: vec![None; pointers.len()],
            ..Self::default()
        };
        // The gap bytes the window may still read: what its values leave of `total`.
        let values = order.iter().map(|(p, _)| u64::from(p.length)).sum::<u64>();
        let mut gaps = joins.total.saturating_sub(values);
        for (p, at) in order {
            let length = u64::from(p.length);
            let extents = gather.extents.len();
            let gap = |&(file, offset, bytes): &(u32, u64, u64)| {
                (file == p.file).then(|| p.offset.checked_sub(offset + bytes))?
            };
            let joined = (gather.extents.last().and_then(gap))
                .filter(|&gap| joins.joined && (gap == 0 || (gap <= joins.gap && gap <= gaps)));
            match (joined, gather.extents.last_mut()) {
                (Some(gap), Some((_, _, bytes))) => {
                    gather.places[at] = Some((extents - 1, *bytes + gap));
                    gather.left[extents - 1] += 1;
                    *bytes += gap + length;
                    gaps -= gap;
                }
                _ => {
                    gather.places[at] = Some((extents, 0));
                    gather.extents.push((p.file, p.offset, length));
                    gather.left.push(1);
                }
            }
        }
        gather.read = vec![Extent::Unread; gather.extents.len()];
        gather.count = gather.left.clone();
        gather
    }
}

fn check_value_range(files: &BTreeMap<u32, RunFile>, p: Pointer) -> Result<(), Refusal> {
    let named = files.get(&p.file).filter(|f| f.values);
    let named = named.ok_or_else(|| damage("a pointer names no listed value file"))?;
    if p.length == 0 {
        return Err(damage("a pointer names an empty value"));
    }
    if p.length as usize > MAX_BATCH_BYTES {
        return Err(damage("a pointer names a value past the batch limit"));
    }
    let end = p.offset.checked_add(p.length.into());
    if p.offset < UNIT || end.is_none_or(|end| end > named.end) {
        return Err(damage(
            "a pointer names bytes past its value file's published end",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/native_parts/advice.rs"]
mod advice_tests;
