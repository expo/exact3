use super::*;
use exact_store_web::native::{replay, Identity, Replay, IDENTITY};

pub(super) struct Log {
    pub id: Identity,
    pub stream: Group,
    pub logical: u64,
    pub last: u64,
    pub physical: u64,
    pub image: Vec<u8>,
    pub repair: Option<Replay>,
}
impl Log {
    pub fn new(b: &[u8], id: Identity) -> Self {
        Self {
            id,
            stream: Group::new(id),
            logical: UNIT as u64,
            physical: UNIT as u64,
            last: before(b),
            image: b.to_vec(),
            repair: None,
        }
    }
    pub fn load(b: &[u8], id: Identity) -> Result<Self, Refusal> {
        let replay = replay(b, &id)?;
        let mut l = Self::new(&replay.logical[..UNIT], id);
        l.logical = replay.logical.len() as u64;
        l.physical = b.len() as u64;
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
            id: self.id,
            stream: Group::new(self.id),
            logical: self.logical,
            last: self.last,
            physical: self.physical,
            image: self.image.clone(),
            repair: self.repair.clone(),
        }
    }
    pub fn view(&self) -> &[u8] {
        self.repair.as_ref().map_or(&self.image, |r| &r.logical)
    }
    pub fn append(&mut self, file: &File, io: &mut Names, at: u64, b: &[u8]) -> io::Result<()> {
        let last = commit_at(b, at).ok_or(io::ErrorKind::InvalidData)?;
        let (offset, bytes) = self.stream.append(at, b);
        io.put(file, offset, &bytes)?;
        self.physical = offset + bytes.len() as u64;
        self.logical = at + b.len() as u64;
        self.last = last;
        Ok(())
    }
    pub fn cover(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        if let Some((at, bytes)) = self.stream.barrier() {
            io.put(file, at, &bytes)?;
            self.physical = at + bytes.len() as u64;
        }
        Ok(())
    }
    pub fn seal(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        if let Some((at, bytes)) = self.stream.seal(self.logical) {
            io.arm();
            io.put(file, at, &bytes)?;
            self.physical = at + bytes.len() as u64;
            io.barrier(file)?;
        }
        Ok(())
    }
    /// The first unit as written: format 2's header and the file's identity.
    pub fn first(&self) -> io::Result<Vec<u8>> {
        let mut first = self.image[..UNIT].to_vec();
        change_header(&mut first, 1, 2).map_err(data_error)?;
        first[IDENTITY].copy_from_slice(&self.id);
        Ok(first)
    }
    pub fn rewrite(&mut self, file: &File, io: &mut Names, id: Identity) -> io::Result<()> {
        let r = self.repair.take().ok_or(io::ErrorKind::InvalidData)?;
        (self.id, self.stream) = (id, Group::new(id));
        self.last = before(&self.image);
        io.put(file, 0, &self.first()?)?;
        self.physical = UNIT as u64;
        let limit = self.logical;
        let mut starts = r.group_starts.into_iter().skip(1).peekable();
        for (at, n) in r.records {
            if (at + n) as u64 > limit {
                break;
            }
            if starts.next_if_eq(&at).is_some() {
                self.cover(file, io)?;
            }
            self.append(file, io, at as u64, &r.logical[at..at + n])?;
        }
        self.cover(file, io)?;
        // The new root will witness this log. Include the large-group floor in its file sync.
        self.stream.settled();
        if let Some((at, b)) = self.stream.seal(self.logical) {
            io.put(file, at, &b)?;
            self.physical = at + b.len() as u64;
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
