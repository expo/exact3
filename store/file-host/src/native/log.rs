use super::*;
use exact_store_web::native::{log_first, replay, Ids, Replay};

/// A log is allocated in steps of 1 MiB, which read zero until written (LLP
/// 1172.026.004.002.001 §4).
pub(super) const STEP: u64 = 1 << 20;

pub(super) struct Log {
    pub ids: Ids,
    pub stream: Group,
    pub logical: u64,
    pub last: u64,
    pub physical: u64,
    /// The end the last successful barrier on the file covered, which a head names.
    pub synced: u64,
    /// The file's length: its allocated extent.
    pub allocated: u64,
    pub image: Vec<u8>,
    pub repair: Option<Replay>,
}
impl Log {
    pub fn new(b: &[u8], ids: Ids) -> Self {
        Self {
            ids,
            stream: Group::new(ids),
            logical: UNIT as u64,
            physical: UNIT as u64,
            synced: 0,
            allocated: 0,
            last: before(b),
            image: b.to_vec(),
            repair: None,
        }
    }
    /// The log as its chain gives it; `ids` carries the session that would append to it.
    pub fn load(b: &[u8], ids: Ids) -> Result<Self, Refusal> {
        let replay = replay(b, &ids)?;
        let mut l = Self::new(&replay.logical[..UNIT], ids);
        l.logical = replay.logical.len() as u64;
        (l.physical, l.synced, l.allocated) =
            (replay.end as u64, replay.end as u64, b.len() as u64);
        // A record too short to hold its commit is judged by format 1's record check.
        if let Some(&(at, n)) = replay.records.last() {
            l.last = commit_at(&replay.logical[at..at + n], at as u64).unwrap_or(l.last);
        }
        l.repair = Some(replay);
        Ok(l)
    }
    /// A copy to rewrite, leaving this log as loaded until the copy is published.
    pub fn aside(&self) -> Self {
        Self {
            ids: self.ids,
            stream: Group::new(self.ids),
            logical: self.logical,
            last: self.last,
            physical: self.physical,
            synced: self.synced,
            allocated: self.allocated,
            image: self.image.clone(),
            repair: self.repair.clone(),
        }
    }
    pub fn view(&self) -> &[u8] {
        self.repair.as_ref().map_or(&self.image, |r| &r.logical)
    }
    fn put(&mut self, file: &File, io: &mut Names, at: u64, b: &[u8]) -> io::Result<()> {
        io.put(file, at, b)?;
        self.physical = at + b.len() as u64;
        self.allocated = self.allocated.max(self.physical);
        Ok(())
    }
    pub fn append(&mut self, file: &File, io: &mut Names, at: u64, b: &[u8]) -> io::Result<()> {
        let last = commit_at(b, at).ok_or(io::ErrorKind::InvalidData)?;
        let (offset, bytes) = self.stream.append(at, b);
        self.put(file, io, offset, &bytes)?;
        self.logical = at + b.len() as u64;
        self.last = last;
        Ok(())
    }
    pub fn cover(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        if let Some((at, bytes)) = self.stream.barrier() {
            self.put(file, io, at, &bytes)?;
        }
        Ok(())
    }
    /// The barrier on the file succeeded.
    pub fn settled(&mut self) {
        self.stream.settled();
        self.synced = self.physical;
    }
    /// The floor an uncopied group owes, with its copy, under a barrier of its own.
    pub fn seal(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        if let Some((at, bytes)) = self.stream.floor(self.logical) {
            io.arm();
            self.put(file, io, at, &bytes)?;
            io.barrier(file)?;
            self.synced = self.physical;
        }
        Ok(())
    }
    /// The first unit as written: format 2's header, the identities and its CRC-32.
    pub fn first(&self) -> io::Result<Vec<u8>> {
        log_first(&self.image, self.ids.store, self.ids.file).map_err(data_error)
    }
    /// Writes the kept records to `file`, whose identity is `id`, in the groups they were
    /// read in, and the floor the last owes; the caller syncs the file.
    pub fn rewrite(&mut self, file: &File, io: &mut Names, id: u64) -> io::Result<()> {
        let r = self.repair.take().ok_or(io::ErrorKind::InvalidData)?;
        self.ids.file = id;
        self.stream = Group::new(self.ids);
        self.last = before(&self.image);
        let first = self.first()?;
        self.put(file, io, 0, &first)?;
        let limit = self.logical;
        let mut starts = r.group_starts.into_iter().skip(1).peekable();
        for (at, n) in r.records {
            if (at + n) as u64 > limit {
                break;
            }
            if starts.next_if_eq(&at).is_some() {
                self.cover(file, io)?;
                self.stream.settled();
            }
            self.append(file, io, at as u64, &r.logical[at..at + n])?;
        }
        self.cover(file, io)?;
        // The new root will witness this log. Include the large-group floor in its file sync.
        self.stream.settled();
        if let Some((at, b)) = self.stream.floor(self.logical) {
            self.put(file, io, at, &b)?;
        }
        self.logical = limit;
        Ok(())
    }
}

/// The commit number before the log's first, from its header.
fn before(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[24..32].try_into().unwrap()).saturating_sub(1)
}

// The engine's commit field can cross a continuation word.
fn commit_at(b: &[u8], at: u64) -> Option<u64> {
    let mut prefix = [0; 16];
    let mut i = 0;
    for (j, byte) in prefix.iter_mut().enumerate() {
        if j != 0 && (at + i as u64).is_multiple_of(UNIT as u64) {
            i += 8;
        }
        *byte = *b.get(i)?;
        i += 1;
    }
    Some(u64::from_le_bytes(prefix[8..].try_into().ok()?))
}
