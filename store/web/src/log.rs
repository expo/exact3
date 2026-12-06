use super::format::{
    boundary, checksum, damage, entry_header, file_error, header, kind, u32_at, u64_at, Checksum,
    Wide, ENTRY_HEADER, UNIT,
};
use super::rows::{CARRIED, CHECKSUMMED, COPIED};
use super::{OpenFailure, Rows};
use exact_store_api::{validate_key, Batch, Epoch, Refusal, MAX_BATCH_BYTES};
use exact_store_files::{FileLayer, FileNumber, Refusal as FileRefusal};

const PAGE: usize = UNIT as usize;
const PREFIX: usize = 28;
const CONTINUATION: usize = 8;
pub(crate) const RECORD_OVERHEAD: usize = PREFIX + 4;

#[derive(Clone, Copy, Default)]
pub(crate) struct Log {
    pub(crate) end: u64,
    pub(crate) record_bytes: u64,
    pub(crate) number: u64,
    pub(crate) through: u64,
    pub(crate) previous: u32,
}

pub(crate) struct Head {
    pub(crate) epoch: Epoch,
    pub(crate) first: u64,
    previous: u32,
    pub(crate) extent: u64,
}

pub(crate) fn head(
    files: &mut impl FileLayer,
    file: FileNumber,
    reserved: bool,
) -> Result<Option<Head>, Refusal> {
    let extent = match files.len(file) {
        Err(FileRefusal::NotFound) if reserved => return Err(Refusal::Busy),
        result => result.map_err(file_error)?,
    };
    let mut bytes = [0; PAGE];
    let read = &mut bytes[..extent.min(UNIT) as usize];
    if !read.is_empty() {
        files.read(file, 0, read).map_err(file_error)?;
    }
    if reserved && extent <= UNIT && read.iter().all(|&byte| byte == 0) {
        return Ok(None);
    }
    let kind = kind(read)?;
    let stored_checksum = u32_at(read, 32);
    let (words, _) = bytes.as_chunks::<8>();
    let epoch = u64::from_le_bytes(words[2]);
    let first = u64::from_le_bytes(words[3]);
    if kind != 2
        || (!reserved && extent < UNIT)
        || stored_checksum != Some(checksum(&[&bytes[16..32]]))
        || bytes[36..].iter().any(|&byte| byte != 0)
        || first == 0
    {
        return Err(damage("invalid first log unit"));
    }
    Ok(Some(Head {
        epoch,
        first,
        previous: checksum(&[&bytes]),
        extent,
    }))
}

pub(crate) fn initialize(
    files: &mut impl FileLayer,
    file: FileNumber,
    epoch: Epoch,
    number: u64,
) -> Result<Log, Refusal> {
    let mut first = header(2);
    let next = number.checked_add(1).ok_or(Refusal::Full)?;
    let identity = [epoch.to_le_bytes(), next.to_le_bytes()];
    let identity = identity.as_flattened();
    first.extend_from_slice(identity);
    first.extend(checksum(&[identity]).to_le_bytes());
    first.resize(PAGE, 0);
    crate::write_span!(Write, first.len(), files.write(file, 0, &first)).map_err(file_error)?;
    crate::write_span!(Sync, 0, files.flush(file)).map_err(file_error)?;
    Ok(Log {
        end: UNIT,
        record_bytes: 0,
        number,
        through: number,
        previous: checksum(&[&first]),
    })
}

pub(crate) fn framed_length(start: u64, bytes: usize) -> usize {
    let first = (UNIT - start % UNIT) as usize;
    bytes + CONTINUATION * bytes.saturating_sub(first).div_ceil(PAGE - CONTINUATION)
}

/// A batch's bytes as a record, and its entries: what an open replays of it.
pub(crate) fn measure(batch: &Batch) -> (u64, u64) {
    let entry = |(bytes, count), (key, value): (&[u8], Option<&[u8]>)| {
        let length = ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len);
        (bytes + length as u64, count + 1)
    };
    batch.entries().fold((RECORD_OVERHEAD as u64, 0), entry)
}

pub(crate) fn encode(batch: &Batch, log: &Log, number: u64) -> (Vec<u8>, u32, u64) {
    let record_bytes = measure(batch).0 as usize;
    let length = record_bytes - RECORD_OVERHEAD;
    let mut record = Frame {
        bytes: Vec::with_capacity(framed_length(log.end, record_bytes)),
        left: (UNIT - log.end % UNIT) as usize,
        checksum: Checksum::default(),
    };
    let length = length as u32;
    for field in [
        &length.to_le_bytes()[..],
        &(!length).to_le_bytes(),
        &number.to_le_bytes(),
        &log.through.to_le_bytes(),
        &log.previous.to_le_bytes(),
    ] {
        record.write(field, true);
    }
    for (key, value) in batch.entries() {
        record.write(&entry_header(key, value), true);
        record.write(key, true);
        if let Some(value) = value {
            record.write(value, true);
        }
    }
    let crc = record.checksum.finish();
    record.write(&crc.to_le_bytes(), false);
    (record.bytes, crc, record_bytes as u64)
}

struct Frame {
    bytes: Vec<u8>,
    left: usize,
    checksum: Checksum,
}

impl Frame {
    fn write(&mut self, mut bytes: &[u8], checksummed: bool) {
        while !bytes.is_empty() {
            if self.left == 0 {
                self.bytes.extend([0; CONTINUATION]);
                self.left = PAGE - CONTINUATION;
            }
            let (part, rest) = bytes.split_at_checked(self.left).unwrap_or((bytes, &[]));
            if checksummed {
                self.checksum.extend(&mut self.bytes, part);
            } else {
                self.bytes.extend(part);
            }
            self.left -= part.len();
            bytes = rest;
        }
    }
}

/// The bytes one replay read fetches, unless a record needs more to be whole.
pub(crate) const SPAN: u64 = 64 * UNIT;

struct Reader<'a, F> {
    files: &'a mut F,
    file: FileNumber,
    extent: u64,
    padding_valid: bool,
    #[cfg(test)]
    defect: super::checks::Defect,
    #[cfg(test)]
    ignore_checksum: bool,
    /// The first `held` of `bytes` are the file's from `base`, a unit boundary.
    base: u64,
    held: usize,
    bytes: Vec<u8>,
    /// Built at the first record: a log that holds none builds no table.
    wide: Option<Wide>,
    rows: Rows,
}

impl<F: FileLayer> Reader<'_, F> {
    /// Holds the file from the unit of `keep` to `to`, or says that it ends before `to`.
    /// Bytes held already are kept and not read again.
    fn hold(&mut self, keep: u64, to: u64) -> Result<bool, Refusal> {
        if to > self.extent {
            return Ok(false);
        }
        let end = self.base + self.held as u64;
        if keep >= self.base && to <= end {
            return Ok(true);
        }
        let base = keep - keep % UNIT;
        let kept = if (self.base..=end).contains(&base) {
            (base - self.base) as usize..self.held
        } else {
            0..0
        };
        let span = SPAN;
        #[cfg(test)]
        let span = if self.defect == super::checks::Defect::ReplayByUnit {
            UNIT
        } else {
            span
        };
        let from = base + kept.len() as u64;
        let more = (to.max(from + span).min(self.extent) - from) as usize;
        let held = kept.len() + more;
        if held > self.bytes.len() {
            // The window is zeroed once, when it is made or must grow for a record.
            // Zeroed by doubling: built for size, a fill of the whole takes a byte a step.
            let size = held.max(2 * self.bytes.len());
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(size).map_err(|_| Refusal::Full)?;
            bytes.resize(size.min(64), 0);
            while bytes.len() < size {
                bytes.extend_from_within(..bytes.len().min(size - bytes.len()));
            }
            bytes[..kept.len()].copy_from_slice(&self.bytes[kept.clone()]);
            self.bytes = bytes;
        } else {
            self.bytes.copy_within(kept.clone(), 0);
        }
        self.rows.count(CARRIED, kept.len());
        (self.base, self.held) = (base, held);
        self.files
            .read(self.file, from, &mut self.bytes[held - more..held])
            .map_err(file_error)
            .map(|()| true)
    }

    /// The next bytes of a record that began at `start`: at most `count` of them at `pos`
    /// and within its unit, after the continuation that begins a unit inside a record.
    fn part(
        &mut self,
        keep: u64,
        start: u64,
        pos: &mut u64,
        count: usize,
    ) -> Result<Option<std::ops::Range<usize>>, Refusal> {
        if pos.is_multiple_of(UNIT) && *pos != start {
            if !self.hold(keep, *pos + CONTINUATION as u64)? {
                return Ok(None);
            }
            let at = (*pos - self.base) as usize;
            self.padding_valid &= self.bytes[at..at + CONTINUATION] == [0; CONTINUATION];
            *pos += CONTINUATION as u64;
        }
        let count = (count as u64).min(UNIT - *pos % UNIT);
        if !self.hold(keep, *pos + count)? {
            return Ok(None);
        }
        let at = (*pos - self.base) as usize;
        *pos += count;
        Ok(Some(at..at + count as usize))
    }

    fn fill(
        &mut self,
        keep: u64,
        start: u64,
        pos: &mut u64,
        mut out: &mut [u8],
    ) -> Result<bool, Refusal> {
        while !out.is_empty() {
            let Some(part) = self.part(keep, start, pos, out.len())? else {
                return Ok(false);
            };
            let (head, rest) = out.split_at_mut(part.len());
            self.rows.count(COPIED, part.len());
            head.copy_from_slice(&self.bytes[part]);
            out = rest;
        }
        Ok(true)
    }

    /// The complete record at `start` that `wanted` accepts. The file stays held from
    /// `keep`, and so does the whole of a record within the batch bound.
    fn record(
        &mut self,
        keep: u64,
        start: u64,
        wanted: &dyn Fn(&Prefix) -> bool,
    ) -> Result<Option<Record>, Refusal> {
        self.padding_valid = true;
        let mut end = start;
        let mut prefix = [0; PREFIX];
        if !self.fill(keep, start, &mut end, &mut prefix)? {
            return Ok(None);
        }
        let Some(record) = Prefix::read(&prefix).filter(wanted) else {
            return Ok(None);
        };
        if record.length as u64 + 4 > self.extent - end {
            return Ok(None);
        }
        // The stated length is untrusted: a record above the batch bound is verified
        // a span at a time and not held.
        let whole = record.length <= MAX_BATCH_BYTES;
        let framed = framed_length(start, RECORD_OVERHEAD + record.length.min(MAX_BATCH_BYTES));
        if whole && !self.hold(keep, start + framed as u64)? {
            return Ok(None);
        }
        let body = end;
        let mut sum = Checksum::default();
        sum.update(&prefix);
        self.rows.count(CHECKSUMMED, PREFIX);
        let mut left = record.length;
        while left != 0 {
            let keep = if whole { keep } else { end };
            let Some(part) = self.part(keep, start, &mut end, left)? else {
                return Ok(None);
            };
            left -= part.len();
            self.rows.count(CHECKSUMMED, part.len());
            #[cfg(test)]
            if self.defect == super::checks::Defect::ReplayTwice {
                self.rows.count(CHECKSUMMED, part.len());
                Wide::new().update(&mut Checksum::default(), &self.bytes[part.clone()]);
            }
            let wide = self.wide.get_or_insert_with(Wide::new);
            wide.update(&mut sum, &self.bytes[part]);
        }
        let mut trailer = [0; 4];
        let keep = if whole { keep } else { end };
        if !self.fill(keep, start, &mut end, &mut trailer)? {
            return Ok(None);
        }
        let crc = sum.finish();
        let valid = trailer == crc.to_le_bytes();
        #[cfg(test)]
        let valid = valid || self.ignore_checksum;
        Ok(valid.then_some(Record {
            body,
            end,
            crc,
            prefix: record,
        }))
    }

    /// Stores the entries of the held record that began at `start`, in their order, each
    /// key and value copied once to the memtable. Says whether they fill `left` bytes
    /// at `pos` with valid keys.
    fn entries(&mut self, start: u64, mut pos: u64, mut left: usize) -> Result<bool, Refusal> {
        #[cfg(test)]
        let mut seen = false;
        while left != 0 {
            let mut header = [0; ENTRY_HEADER];
            if left < ENTRY_HEADER || !self.fill(start, start, &mut pos, &mut header)? {
                return Ok(false);
            }
            let key = u16::from_le_bytes([header[0], header[1]]) as usize;
            let value = u32_at(&header, 2).filter(|&length| length != u32::MAX);
            let value = value.map(|length| length as usize);
            let Some(size) = key.checked_add(value.unwrap_or(0)) else {
                return Ok(false);
            };
            left -= ENTRY_HEADER;
            if size > left {
                return Ok(false);
            }
            left -= size;
            #[cfg(test)]
            {
                use super::checks::Defect;
                if self.defect == Defect::DropLastEdit && seen && left == 0 {
                    break;
                }
                if self.defect == Defect::ReplayPerEntry {
                    std::hint::black_box(vec![0u8; key]);
                }
                seen = true;
            }
            let buffer = self.rows.room(size);
            let mut copied = 0;
            while copied != size {
                let Some(part) = self.part(start, start, &mut pos, size - copied)? else {
                    return Ok(false);
                };
                copied += part.len();
                self.rows.buffers[buffer].extend(&self.bytes[part]);
            }
            self.rows.count(COPIED, size);
            let stored = &self.rows.buffers[buffer];
            #[cfg(test)]
            if self.defect == super::checks::Defect::ReplayTwice {
                self.rows.count(COPIED, size);
                std::hint::black_box(stored[stored.len() - size..].to_vec());
            }
            if validate_key(&stored[stored.len() - size..][..key]).is_err() {
                return Ok(false);
            }
            self.rows.gather(buffer, key, value);
        }
        Ok(true)
    }
}

struct Prefix {
    length: usize,
    number: u64,
    through: u64,
    previous: u32,
}

impl Prefix {
    fn read(bytes: &[u8]) -> Option<Self> {
        let length = u32_at(bytes, 0)?;
        (!length == u32_at(bytes, 4)?).then_some(Self {
            length: length as usize,
            number: u64_at(bytes, 8)?,
            through: u64_at(bytes, 16)?,
            previous: u32_at(bytes, 24)?,
        })
    }

    fn chains(&self, next: Option<u64>, previous: u32) -> bool {
        Some(self.number) == next && self.previous == previous
    }
}

struct Record {
    body: u64,
    end: u64,
    crc: u32,
    prefix: Prefix,
}

pub(crate) fn validate(
    files: &mut impl FileLayer,
    file: FileNumber,
    head: &Head,
    #[cfg(test)] defect: super::checks::Defect,
) -> Result<(Log, Rows, u64), Refusal> {
    let mut reader = Reader {
        files,
        file,
        extent: head.extent,
        padding_valid: true,
        base: 0,
        held: 0,
        bytes: Vec::new(),
        wide: None,
        rows: Rows::default(),
        #[cfg(test)]
        defect,
        #[cfg(test)]
        ignore_checksum: defect == super::checks::Defect::Checksum,
    };
    #[cfg(test)]
    if defect == super::checks::Defect::EagerTables {
        reader.wide = Some(Wide::new());
    }
    #[cfg(test)]
    if let super::checks::Defect::Rows(seeded) = defect {
        reader.rows.seeded = seeded;
    }
    let mut log = Log {
        end: UNIT,
        record_bytes: 0,
        number: head.first - 1,
        through: head.first - 1,
        previous: head.previous,
    };
    loop {
        let aligned = boundary(log.end)?;
        let next = log.number.checked_add(1);
        let previous = log.previous;
        let mut found = None;
        let mut start = aligned;
        if aligned != log.end {
            let flushed = |p: &Prefix| p.chains(next, previous) && p.through >= log.number;
            found = reader.record(log.end, aligned, &flushed)?;
        }
        if found.is_none() {
            start = log.end;
            found = reader.record(log.end, log.end, &|_| true)?;
        }
        let sequence = || damage("complete log record does not follow its predecessor");
        let Some(record) = found else {
            let nearby = |p: &Prefix| Some(p.number) == next || p.previous == previous;
            if aligned != log.end && reader.record(log.end, aligned, &nearby)?.is_some() {
                return Err(sequence());
            }
            break;
        };
        let prefix = record.prefix;
        if !prefix.chains(next, previous) || prefix.through >= prefix.number {
            return Err(sequence());
        }
        // The rows are dropped with the refusal, so an entry is applied as it decodes.
        if !reader.padding_valid
            || prefix.length > MAX_BATCH_BYTES
            || !reader.entries(start, record.body, prefix.length)?
        {
            return Err(damage(
                "complete log record has invalid entries or continuation",
            ));
        }
        log = Log {
            end: record.end,
            record_bytes: log.record_bytes + (RECORD_OVERHEAD + prefix.length) as u64,
            number: prefix.number,
            through: prefix.through,
            previous: record.crc,
        };
    }

    let aligned = boundary(log.end)?;
    let mut keep = head.extent.min(aligned);
    if keep > log.end {
        reader.hold(log.end, keep)?;
        let tail = (log.end - reader.base) as usize..(keep - reader.base) as usize;
        if reader.bytes[tail].iter().any(|&byte| byte != 0) {
            keep = log.end;
        }
    }
    #[cfg(test)]
    {
        reader.ignore_checksum = false;
    }
    let mut probe = aligned;
    while probe < head.extent {
        let later = |p: &Prefix| p.through > log.number && p.through < p.number;
        if reader.record(probe, probe, &later)?.is_some() && reader.padding_valid {
            return Err(damage(
                "a surviving record proves that flushed log data is missing",
            ));
        }
        probe = boundary(probe.checked_add(1).ok_or(Refusal::Full)?)?;
    }
    #[cfg(test)]
    if defect == super::checks::Defect::ReplayKeepsLog {
        reader.rows.buffers.push(vec![0; head.extent as usize]);
    }
    reader.rows.order();
    Ok((log, reader.rows, keep))
}

pub(crate) fn repair(
    files: &mut impl FileLayer,
    file: FileNumber,
    extent: u64,
    keep: u64,
    mut log: Log,
    #[cfg(test)] defect: super::checks::Defect,
) -> Result<Option<Log>, OpenFailure> {
    let aligned = boundary(log.end)?;
    let repair = |error| OpenFailure {
        refusal: file_error(error),
        during_repair: true,
    };
    if extent > keep {
        files.truncate(file, keep).map_err(repair)?;
    }
    let certification = (|| {
        if aligned != keep {
            files.truncate(file, aligned)?;
        }
        #[cfg(test)]
        if defect == super::checks::Defect::UncertifiedEmptyLog
            && extent == aligned
            && log.end == UNIT
        {
            return Ok(());
        }
        // Even where this open cut nothing and the log holds no record: a cut that an
        // earlier open made and did not flush is still pending, and the bytes it cut
        // could meet the next record's in a crash.
        files.flush(file)
    })();
    match certification {
        Ok(()) => {}
        #[cfg(test)]
        Err(FileRefusal::NoSpace) if defect == super::checks::Defect::HideFullRepair => {
            return Err(repair(FileRefusal::NoSpace));
        }
        Err(FileRefusal::NoSpace) => return Ok(None),
        Err(error) => return Err(repair(error)),
    }
    log.end = aligned;
    #[cfg(test)]
    if defect == super::checks::Defect::StaleOpenThrough {
        return Ok(Some(log));
    }
    log.through = log.number;
    Ok(Some(log))
}
