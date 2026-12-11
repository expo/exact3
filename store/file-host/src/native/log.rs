use super::*;
use exact_store_web::native::{log_first, replay, segment_data, Ids, Replay, Segment};

/// A log is allocated in steps of 1 MiB, which read zero until written (LLP
/// 1172.026.004.002.001 §4).
pub(super) const STEP: u64 = 1 << 20;
/// A live log file past this owes its replacement at the next freeze, and no log file
/// passes `EXTENT`: a commit that would take the live file past `WAIT` waits for the
/// replacement (LLP 1172.026.004.002.003 §4).
pub(super) const REPLACE: u64 = 8 << 20;
pub(super) const EXTENT: u64 = 12 << 20;
pub(super) const WAIT: u64 = 11 << 20;
pub(super) const FLOOR_RESERVE: u64 = 2 * UNIT as u64;
pub(super) const REST_PREFIX: u64 = 2 << 20;

/// One log file: its chain of groups, which holds the engine's logs as segments.
pub(super) struct Log {
    pub ids: Ids,
    pub stream: Group,
    pub physical: u64,
    /// The end the last successful barrier on the file covered, which a head names.
    pub synced: u64,
    /// The end the last barrier on the file covered, inside a group or not.
    pub durable: u64,
    /// The file's length: its allocated extent.
    pub allocated: u64,
    /// The end of the written room in this inode, and whether space refused more.
    pub fill_end: u64,
    pub fill_refused: bool,
    pub tail: Tail,
    /// The engine's open cut a record the chain holds.
    pub cut: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Tail {
    /// The decoder's chain until the open settles it.
    Scanned(Chained),
    /// The first append places the preceding session’s floor in its reserved units.
    PendingFloor {
        session: u64,
        logical: u64,
    },
    Ready,
}

#[derive(Clone, Copy)]
pub(super) struct Chained {
    pub end: u64,
    pub zero: bool,
    pub fresh: bool,
    pub floor: Option<u64>,
    pub copied_end: Option<(u64, u64)>,
}

/// One of the engine's logs: a segment of a log file, from its segment frame.
pub(super) struct Seg {
    /// The log file holding it.
    pub file: u32,
    /// The offset of its segment frame's primary.
    pub frame: u64,
    pub epoch: u64,
    pub first: u64,
    /// The engine's view and its logical end.
    pub image: Vec<u8>,
    pub logical: u64,
    /// Its records and groups as an open read them, until the open settles the log.
    pub repair: Option<(Vec<(usize, usize)>, Vec<usize>)>,
    /// Whether its frame is written: a creation's first segment, or one an open found
    /// absent at its root's named place, writes it before its first record.
    pub framed: bool,
}

impl Seg {
    pub fn read(file: u32, s: Segment) -> Self {
        Self {
            file,
            frame: s.frame as u64,
            epoch: s.epoch(),
            first: s.first(),
            logical: s.logical.len() as u64,
            repair: Some((s.records, s.group_starts)),
            image: s.logical,
            framed: true,
        }
    }
    /// A segment begun by the engine's first unit `b` of log `number`.
    pub fn begun(file: u32, frame: u64, b: &[u8]) -> Self {
        let field = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        Self {
            file,
            frame,
            epoch: field(16),
            first: field(24),
            image: b[..UNIT].to_vec(),
            logical: UNIT as u64,
            repair: None,
            framed: true,
        }
    }
    /// A segment frame's data for this segment, the engine's log `number`.
    pub fn frame_data(&self, number: u32) -> io::Result<Vec<u8>> {
        segment_data(number, &self.image[..UNIT]).map_err(data_error)
    }
    pub fn view(&self) -> &[u8] {
        &self.image
    }
}

impl Log {
    pub fn new(ids: Ids) -> Self {
        Self {
            ids,
            stream: Group::new(ids),
            physical: UNIT as u64,
            synced: 0,
            durable: 0,
            allocated: 0,
            fill_end: 0,
            fill_refused: false,
            tail: Tail::Ready,
            cut: false,
        }
    }
    /// The log file as its chain gives it from the segment frame at `from`, to `until`
    /// where it holds a frozen segment alone; `ids` carries the session that would append.
    pub fn load(
        b: &[u8],
        ids: Ids,
        from: u64,
        until: Option<u64>,
    ) -> Result<(Self, Replay), Refusal> {
        let r = replay(b, &ids, from as usize, until.map(|u| u as usize))?;
        let mut l = Self::new(ids);
        let end = r.end as u64;
        (l.physical, l.synced, l.durable, l.allocated) = (end, end, end, b.len() as u64);
        l.tail = Tail::Scanned(Chained {
            end,
            zero: r.zero,
            fresh: r.fresh,
            copied_end: r.copied_end,
            floor: r.floor.map(|f| f as u64),
        });
        Ok((l, r))
    }
    pub fn chain(&self) -> Option<Chained> {
        match self.tail {
            Tail::Scanned(chain) => Some(chain),
            _ => None,
        }
    }
    /// The open found the log clean: its session appends after the chain's end, which a
    /// head names as synced.
    pub fn resume(&mut self) {
        if let Tail::Scanned(r) = self.tail {
            self.tail = Tail::Ready;
            self.stream = Group::at(self.ids, r.end);
            (self.physical, self.synced, self.durable) = (r.end, r.end, r.end);
        }
    }
    pub fn resume_after_group(&mut self, end: u64, session: u64, logical: u64) {
        self.tail = Tail::PendingFloor { session, logical };
        self.physical = end + FLOOR_RESERVE;
        self.stream = Group::at(self.ids, self.physical);
    }

    /// The whole old group, including both copies, is already durable. A cut
    /// before this floor survives cannot admit a frame of the new session.
    fn place_floor(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        let Tail::PendingFloor { session, logical } = self.tail else {
            return Ok(());
        };
        let mut old = Group::after_group(
            Ids {
                session,
                ..self.ids
            },
            self.synced,
        );
        let (at, floor) = old.close(logical).ok_or(io::ErrorKind::InvalidData)?;
        io.put(file, at, &floor)?;
        self.tail = Tail::Ready;
        Ok(())
    }

    fn put(&mut self, file: &File, io: &mut Names, at: u64, b: &[u8]) -> io::Result<()> {
        self.place_floor(file, io)?;
        io.put(file, at, b)?;
        self.physical = at + b.len() as u64;
        self.allocated = self.allocated.max(self.physical);
        Ok(())
    }
    /// The engine's record `b` at `at` in segment `seg`.
    pub fn append(
        &mut self,
        seg: &mut Seg,
        file: &File,
        io: &mut Names,
        at: u64,
        b: &[u8],
    ) -> io::Result<()> {
        let (offset, bytes) = self.stream.append(at, b);
        self.put(file, io, offset, &bytes)?;
        drop(bytes);
        seg.logical = at + b.len() as u64;
        let end = seg.logical as usize;
        seg.image.resize(end.max(seg.image.len()), 0);
        seg.image[at as usize..end].copy_from_slice(b);
        Ok(())
    }
    /// A segment frame and its copy in the open group, or opening one, with no barrier of
    /// its own; a freeze closes an open group first (LLP 1172.026.004.002.003 §4). Answers
    /// the frame's offset.
    pub fn segment(&mut self, file: &File, io: &mut Names, data: Vec<u8>) -> io::Result<u64> {
        let (at, bytes, primary) = self.stream.host(data);
        self.put(file, io, at, &bytes)?;
        Ok(primary)
    }
    pub fn cover(&mut self, file: &File, io: &mut Names) -> io::Result<()> {
        self.place_floor(file, io)?;
        if let Some((at, bytes)) = self.stream.barrier() {
            self.put(file, io, at, &bytes)?;
        }
        Ok(())
    }
    /// The barrier on the file succeeded.
    pub fn settled(&mut self) {
        self.stream.settled();
        self.physical = self.stream.place();
        (self.synced, self.durable) = (self.physical, self.physical);
    }
    /// The floor an uncopied group owes, with its copy, under a barrier of its own, naming
    /// the live segment's logical end.
    pub fn seal(&mut self, file: &File, io: &mut Names, logical: u64) -> io::Result<()> {
        if let Some((at, bytes)) = self.stream.floor(logical) {
            io.arm();
            self.put(file, io, at, &bytes)?;
            io.barrier(file)?;
            self.floored();
        }
        Ok(())
    }
    /// The owed witness in one barrier: where a group is open, its first frame, already
    /// written after the uncopied group, made durable by a barrier that closes nothing, so
    /// the engine's next record continues the group; otherwise the floor (LLP
    /// 1172.026.004.002.003 §8). A barrier writes no byte, so it adds no image a cut reaches.
    pub fn witness(&mut self, file: &File, io: &mut Names, logical: u64) -> io::Result<()> {
        if !self.stream.open() {
            return self.seal(file, io, logical);
        }
        io.arm();
        io.barrier(file)?;
        self.durable = self.physical;
        Ok(())
    }
    /// A floor and its copy are synced: the log ends after the copy's unit, where the next
    /// session may begin.
    fn floored(&mut self) {
        self.physical = self.stream.place();
        (self.synced, self.durable) = (self.physical, self.physical);
    }
    /// At head exhaustion, check whether closing the stream advances its synced end.
    pub fn needs_close(&self, logical: u64) -> bool {
        // An open group needs a barrier. A closed group has no buffered copy, so
        // test for its floor on a copy of the stream state.
        self.stream.open() || self.stream.clone().close(logical).is_some()
    }
    /// A close: an open group covered as a strict commit's is, then a floor with its copy
    /// under its own barrier after any group since the last floor (§3).
    pub fn close(&mut self, file: &File, io: &mut Names, logical: u64) -> io::Result<()> {
        if self.stream.open() {
            io.arm();
            self.cover(file, io)?;
            io.barrier(file)?;
            self.settled();
        }
        if let Some((at, bytes)) = self.stream.close(logical) {
            io.arm();
            self.put(file, io, at, &bytes)?;
            io.barrier(file)?;
            self.floored();
        }
        Ok(())
    }
    /// The first unit: format 2's header of a log, the identities and its CRC-32.
    pub fn first(&self) -> Vec<u8> {
        log_first(self.ids.store, self.ids.file)
    }
    /// The kept records of `segs` (log number and segment), each segment after its frame
    /// opening a group and its records in the groups they were read in, each group with its
    /// copy where it has one, then a floor with its copy, as the bytes of a fresh log whose
    /// identity is `id` (LLP 1172.026.004.002.001 §3, step 4; LLP 1172.026.004.002.003 §6,
    /// Unclean). Each segment's frame is moved to its place in the fresh log.
    pub fn rewrite(
        &mut self,
        id: u64,
        segs: &mut [(u32, &mut Seg)],
        _floor_anyway: bool,
    ) -> io::Result<Vec<u8>> {
        self.ids.file = id;
        self.stream = Group::new(self.ids);
        let mut out = self.first();
        if let [(_, seg)] = segs {
            if seg
                .repair
                .as_ref()
                .is_some_and(|(records, _)| records.is_empty())
            {
                (seg.frame, seg.framed) = (UNIT as u64, false);
                #[cfg(test)]
                if _floor_anyway {
                    let (_, bytes) = self.stream.floor_anyway(UNIT as u64).unwrap();
                    out.extend(bytes);
                }
                self.physical = out.len() as u64;
                return Ok(out);
            }
        }
        let mut put = |at: u64, b: &[u8]| {
            let end = at as usize + b.len();
            out.resize(out.len().max(end), 0);
            out[at as usize..end].copy_from_slice(b);
        };
        let mut end = UNIT as u64;
        for (number, seg) in segs.iter_mut() {
            let (records, starts) = seg.repair.as_ref().ok_or(io::ErrorKind::InvalidData)?;
            let mut starts = starts.iter().peekable();
            if let Some((at, b)) = self.stream.barrier() {
                put(at, &b);
            }
            self.stream.settled();
            let (at, bytes, primary) = self.stream.host(seg.frame_data(*number)?);
            put(at, &bytes);
            (seg.frame, seg.framed) = (primary, true);
            end = UNIT as u64;
            for &(at, n) in records {
                if (at + n) as u64 > seg.logical {
                    break;
                }
                if starts.next_if_eq(&&at).is_some() {
                    if let Some((at, b)) = self.stream.barrier() {
                        put(at, &b);
                    }
                    self.stream.settled();
                }
                let data = &seg.image[at..at + n];
                let (offset, bytes) = self.stream.append(at as u64, data);
                put(offset, &bytes);
                end = (at + n) as u64;
            }
            seg.image.truncate(end as usize);
            seg.logical = end;
        }
        if let Some((at, b)) = self.stream.barrier() {
            put(at, &b);
        }
        self.stream.settled();
        if let Some((at, b)) = self.stream.close(end) {
            put(at, &b);
        }
        self.physical = self.stream.place();
        Ok(out)
    }
}
