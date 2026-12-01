//! The browser host's fixed pool of files, LLP 1172.026.004.000 §1.
use exact_store_api::{Epoch, Refusal};
use exact_store_files::{
    FileInventory, FileLayer, FileNumber, FileRequests, Refusal as FileRefusal,
};
use exact_store_web::{Host, LeasePolicy, OpenFailure, Requests, WebDirectory, WebStore};
use std::{cell::RefCell, path::Path, rc::Rc, vec::Vec};

pub(crate) const UNIT: usize = 4096;
/// Two logs, the six listed runs, the outputs of a flush and of a merge, and the two
/// files asked for ahead are held at once. That is the whole pool, with no margin.
pub(crate) const FILES: usize = 12;
/// A write above this is issued as pieces that meet on unit boundaries.
pub(crate) const PIECE: usize = 1 << 20;
/// Raw files 0 and 1 are the manifest's slots. Pool file `i` is raw file `FIRST + i`.
const FIRST: FileNumber = 2;
const MAGIC: [u8; 12] = *b"ExPF\r\n\x1a\0\x01\0\0\0";

#[derive(Clone, Copy, Eq, PartialEq)]
enum Slot {
    /// Free, and known to hold no byte.
    Empty,
    /// Free, with bytes that are no unit. It is emptied and flushed before its next unit.
    Stale,
    /// Chosen for this number by a hand-out that was refused. Its unit is to be written.
    Chosen(FileNumber),
    /// The number's unit is written and its flush was refused. The store has not the file.
    Written(FileNumber),
    Holds(FileNumber),
}

/// A pool that is wrong in one way. A release has only `Sound`.
#[derive(Clone, Copy, Eq, PartialEq)]
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) enum Seed {
    Sound,
    UnflushedUnit,
    UnitOverStaleBytes,
    FreedByUnit,
    UncheckedUnit,
    ReusesHeld,
    SecondUnit,
    HandsOutFirst,
    Unclaimed,
    Unchecked,
    ExtraCall,
    ReadsManifestsTwice,
    UnalignedPieces,
    AsksLength,
    GrowsInventory,
    TrustsLength,
    LengthAfterFlush,
    NewByFiles,
}

struct State<F> {
    raw: F,
    slots: Vec<Slot>,
    /// The bytes each pool file holds, kept from its read at open and each call since.
    lengths: Vec<u64>,
    /// Bit `i` is set while a refused write or truncate has left pool file `i` at a
    /// length that is not known. Its next length is asked of the file.
    unsure: u64,
    piece: usize,
    #[cfg(test)]
    seed: Seed,
}

pub struct Pool<F>(Rc<RefCell<State<F>>>);

/// A pool file to take back (`None`), or to hand out a numbered file in (`Some(number)`).
type Step = (Option<FileNumber>, usize);

impl<F> Clone for Pool<F> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82f6_3b78 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn unit(number: FileNumber) -> [u8; UNIT] {
    let mut unit = [0; UNIT];
    unit[..12].copy_from_slice(&MAGIC);
    unit[12..16].copy_from_slice(&number.to_le_bytes());
    let sum = checksum(&unit[..16]);
    unit[16..20].copy_from_slice(&sum.to_le_bytes());
    unit
}

pub(crate) fn failed(error: FileRefusal) -> Refusal {
    match error {
        FileRefusal::NoSpace => Refusal::Full,
        FileRefusal::Host(reason) => Refusal::HostFailure(reason),
        _ => Refusal::HostFailure("a pool file is missing or short".into()),
    }
}

impl<F: FileLayer> State<F> {
    fn seeded(&self, _seed: Seed) -> bool {
        #[cfg(test)]
        return self.seed == _seed;
        #[cfg(not(test))]
        false
    }

    /// Reads one pool file's unit into `bytes`. A unit that does not verify leaves the
    /// file free, and a file shorter than a unit has none and is not read.
    fn read(&mut self, slot: usize, bytes: &mut [u8; UNIT]) -> Result<(), Refusal> {
        let file = FIRST + slot as FileNumber;
        let length = self.raw.len(file).map_err(failed)?;
        let whole = length >= UNIT as u64;
        if whole {
            self.raw.read(file, 0, bytes).map_err(failed)?;
        }
        let number = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let layout = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        // The zeros after the checksum are compared eight bytes a step.
        let sealed = bytes[16..24] == u64::from(checksum(&bytes[..16])).to_le_bytes()
            && bytes[24..].chunks_exact(8).all(|word| word == [0; 8]);
        let ours = bytes[..8] == MAGIC[..8] && (sealed || self.seeded(Seed::UncheckedUnit));
        let found = if length == 0 {
            Slot::Empty
        } else if !whole || !ours || number < FIRST {
            Slot::Stale
        } else if layout != 1 {
            return Err(Refusal::UnsupportedFormat { version: layout });
        } else if self.slots.contains(&Slot::Holds(number)) {
            let reason = "two pool files hold one file number";
            return Err(Refusal::CannotRecover(reason.into()));
        } else {
            Slot::Holds(number)
        };
        self.slots.push(found);
        self.lengths.push(length);
        Ok(())
    }

    fn place(&mut self, file: FileNumber) -> Result<(FileNumber, u64), FileRefusal> {
        if file < FIRST {
            return Ok((file, 0));
        }
        let held = self
            .slots
            .iter()
            .position(|&slot| slot == Slot::Holds(file));
        let raw = FIRST + held.ok_or(FileRefusal::NotFound)? as FileNumber;
        if self.seeded(Seed::ExtraCall) {
            self.raw.len(raw)?;
        }
        Ok((raw, UNIT as u64))
    }

    /// The pool file a hand-out of `number` goes on in: the one a refused hand-out chose,
    /// else a free one, an empty one before any other.
    fn choice(&self, number: FileNumber) -> Option<usize> {
        // The seed takes the pool file that holds the first log.
        if self.seeded(Seed::ReusesHeld) && self.slots[0] == Slot::Holds(FIRST) {
            return Some(0);
        }
        let free = |want: Slot| self.slots.iter().position(|&slot| slot == want);
        free(Slot::Written(number))
            .or_else(|| free(Slot::Chosen(number)))
            .filter(|_| !self.seeded(Seed::SecondUnit))
            .or_else(|| free(Slot::Empty))
            .or_else(|| free(Slot::Stale))
    }

    /// One step of a hand-out, with one flush. A pool file not known to be empty is emptied.
    /// An empty one gets the unit and then holds the number. The pool file is its number's
    /// from before the unit's write, whatever is then refused: the retry goes on in the same
    /// pool file, so one number never has two units.
    fn give(&mut self, number: FileNumber, slot: usize) -> Result<(), FileRefusal> {
        let file = FIRST + slot as FileNumber;
        match self.slots[slot] {
            Slot::Written(_) => {}
            Slot::Empty => {
                self.slots[slot] = Slot::Chosen(number);
                let wrote = self.raw.write(file, 0, &unit(number));
                self.moved(slot, wrote)?;
                self.lengths[slot] = UNIT as u64;
                self.slots[slot] = Slot::Written(number);
            }
            _ => {
                // A unit written before this truncate is flushed could outlive it, over old bytes.
                self.cut(slot)?;
                if !self.seeded(Seed::UnitOverStaleBytes) {
                    self.raw.flush(file)?;
                }
                (self.slots[slot], self.lengths[slot]) = (Slot::Empty, 0);
                return Ok(());
            }
        }
        if !self.seeded(Seed::UnflushedUnit) {
            self.raw.flush(file)?;
        }
        self.slots[slot] = Slot::Holds(number);
        Ok(())
    }

    /// The next step the store's requests ask for: a finished file or abandoned hand-out
    /// to take back, or else a needed file and the pool file to hand it out in. Busy when
    /// no pool file is free.
    fn owed(
        &self,
        finished: &[FileNumber],
        needed: &[FileNumber],
    ) -> Result<Option<Step>, Refusal> {
        let take = |slot: &Slot| match *slot {
            Slot::Holds(number) => finished.contains(&number),
            Slot::Chosen(number) | Slot::Written(number) => !needed.contains(&number),
            Slot::Empty | Slot::Stale => false,
        };
        if let Some(slot) = self.slots.iter().position(take) {
            return Ok(Some((None, slot)));
        }
        let held = |number: &&FileNumber| self.slots.contains(&Slot::Holds(**number));
        let Some(&number) = needed.iter().find(|number| !held(number)) else {
            return Ok(None);
        };
        let slot = self.choice(number).ok_or(Refusal::Busy)?;
        Ok(Some((Some(number), slot)))
    }

    /// Passes on how a write or a truncate of a pool file went. One that was refused
    /// leaves a length that is not known. So after every call that can change a pool
    /// file's length, or fail after one did, its record is its length or it is unsure.
    fn moved(&mut self, slot: usize, went: Result<(), FileRefusal>) -> Result<(), FileRefusal> {
        let lost = went.is_err() && slot < self.lengths.len() && !self.seeded(Seed::TrustsLength);
        self.unsure |= u64::from(lost) << (slot & 63);
        went
    }

    /// Truncates a pool file to nothing. Its record is nothing from then, whatever the
    /// flush that follows says: the bytes are gone, and the store's room counts none.
    fn cut(&mut self, slot: usize) -> Result<(), FileRefusal> {
        let cut = self.raw.truncate(FIRST + slot as FileNumber, 0);
        self.moved(slot, cut)?;
        if !self.seeded(Seed::LengthAfterFlush) {
            self.lengths[slot] = 0;
            self.unsure &= !(1 << slot);
        }
        Ok(())
    }

    /// Takes back a pool file: emptied and flushed, it is free.
    fn take_back(&mut self, slot: usize) -> Result<(), FileRefusal> {
        let file = FIRST + slot as FileNumber;
        if self.seeded(Seed::FreedByUnit) {
            self.raw.write(file, 0, &[0; UNIT])?;
        } else {
            self.cut(slot)?;
        }
        self.raw.flush(file)?;
        (self.slots[slot], self.lengths[slot]) = (Slot::Empty, 0);
        Ok(())
    }
}

impl<F: FileLayer> Pool<F> {
    pub(crate) fn new(raw: F, piece: usize) -> Self {
        Self(Rc::new(RefCell::new(State {
            raw,
            slots: Vec::new(),
            lengths: Vec::new(),
            unsure: 0,
            piece,
            #[cfg(test)]
            seed: Seed::Sound,
        })))
    }

    #[cfg(test)]
    pub(crate) fn seed(&self, seed: Seed) {
        self.0.borrow_mut().seed = seed;
    }

    /// Each pool file's recorded length, and none where it is not known.
    #[cfg(test)]
    pub(crate) fn records(&self) -> Vec<Option<u64>> {
        let pool = self.0.borrow();
        let known = |(slot, &length)| (pool.unsure >> slot & 1 == 0).then_some(length);
        pool.lengths.iter().enumerate().map(known).collect()
    }

    /// The bytes the pool's files hold, an unsure one as last recorded: the store's size, as the debt reads it.
    pub(crate) fn held(&self) -> u64 {
        self.0.borrow().lengths.iter().sum()
    }

    /// The inventory at open: reads the unit of every pool file not yet read, up to `files`,
    /// through one buffer, into two vectors made at their full length.
    pub(crate) fn scan(&self, files: usize) -> Result<(), Refusal> {
        let mut pool = self.0.borrow_mut();
        let more = files.saturating_sub(pool.slots.len());
        if !pool.seeded(Seed::GrowsInventory) {
            pool.slots.reserve_exact(more);
            pool.lengths.reserve_exact(more);
        }
        let mut unit = [0; UNIT];
        for slot in pool.slots.len()..files {
            pool.read(slot, &mut unit)?;
        }
        Ok(())
    }

    /// Serves the store's file requests after an operation the store accepted, in at most
    /// `steps` steps of one flush each, and returns whether more is owed. Which pool file
    /// holds which number is this host's memory, and it is the writer's only while the
    /// writer's claim holds: `claim` is the store's writer check, made before the first
    /// step unless the accepted call made it. After a refusal the pool prepares no file.
    pub(crate) fn serve<S: FileRequests>(
        &self,
        accepted: bool,
        store: &mut S,
        steps: usize,
        claim: impl FnOnce(&mut S) -> Result<(), Refusal>,
    ) -> Result<bool, Refusal> {
        if !accepted && !self.0.borrow().seeded(Seed::Unclaimed) {
            return Ok(false);
        }
        let mut next = self.0.borrow().owed(store.finished(), store.needed())?;
        if next.is_some() && !self.0.borrow().seeded(Seed::Unchecked) {
            claim(store)?;
        }
        for _ in 0..steps {
            let Some((number, slot)) = next else { break };
            let mut pool = self.0.borrow_mut();
            match number {
                Some(number) => pool.give(number, slot),
                None => pool.take_back(slot),
            }
            .map_err(failed)?;
            next = pool.owed(store.finished(), store.needed())?;
        }
        Ok(next.is_some())
    }

    /// An open: the inventory, the reserved first log, the store's open, then `steps` steps
    /// of its requests. The last answer is whether it found no store and began one.
    pub(crate) fn open<H: Host<Files = Self> + 'static, L: LeasePolicy>(
        &self,
        dir: &WebDirectory<H, L>,
        files: usize,
        epoch: Epoch,
        steps: usize,
    ) -> Result<Opened<Self, L::Guard>, OpenFailure> {
        self.scan(files)?;
        // The manifests are read once: the worker holds both slots through the open.
        let read = dir.read_manifests(Path::new(""))?;
        if self.0.borrow().seeded(Seed::ReadsManifestsTwice) {
            dir.read_manifests(Path::new(""))?;
        }
        // The store is new where no manifest names a log: none is valid, or the newest is the
        // reservation of a new store's open that did not finish, or a destroy's. The seed
        // says it by the files the pool holds, as a worker would by the names it made.
        let fresh = read.first_log();
        let new = fresh.is_some()
            && (!self.0.borrow().seeded(Seed::NewByFiles) || self.present().len() == 2);
        // Do not alter any pool file before `open_read` can refuse a damaged manifestless
        // store (`check_empty`) or a reservation manifest opened below its recorded epoch.
        let ready = match read.epoch() {
            Some(recorded) => epoch >= recorded,
            None => {
                let pool = self.0.borrow();
                let mut empty = true;
                for i in 0..pool.slots.len() {
                    if matches!(pool.slots[i], Slot::Holds(_)) && pool.lengths[i] > UNIT as u64 {
                        empty = false;
                    }
                }
                empty
            }
        };
        if let Some(first) = fresh.filter(|_| ready) {
            // A manifest that reserves a log above 2 is valid and names no file, so every
            // other numbered file is debris, taken back before the log is handed out. With
            // no manifest the reserved log is 2, and the store's open says what the files are.
            let held = self.present();
            let takes = first > FIRST
                && !held.contains(&first)
                && !self.0.borrow().seeded(Seed::HandsOutFirst);
            let debris = &held[if takes { 2 } else { held.len() }..];
            self.serve(true, &mut Asked(debris, &[first]), usize::MAX, |_| Ok(()))
                .map_err(|refusal| match refusal {
                    Refusal::Busy => {
                        Refusal::CannotRecover("no pool file is free for the first log".into())
                    }
                    refusal => refusal,
                })?;
        }
        let mut store = dir.open_read(Path::new(""), epoch, Some(read))?;
        let served = self.serve(true, &mut store, steps, |_| Ok(()));
        Ok((store, served, new))
    }

    /// A destroy takes back every numbered file once the empty manifest is flushed.
    pub(crate) fn destroy<H: Host<Files = Self>, L: LeasePolicy>(
        &self,
        dir: &WebDirectory<H, L>,
        files: usize,
    ) -> Result<Result<bool, Refusal>, Refusal> {
        self.scan(files)?;
        let requests: Requests = dir.destroy_checked(Path::new(""))?;
        let mut asked = Asked(requests.finished(), &[]);
        Ok(self.serve(true, &mut asked, usize::MAX, |_| Ok(())))
    }
}

type Opened<F, L> = (WebStore<F, L>, Result<bool, Refusal>, bool);

/// Finished files to take back and needed files to hand out.
pub(crate) struct Asked<'a>(pub &'a [FileNumber], pub &'a [FileNumber]);

impl FileRequests for Asked<'_> {
    fn needed(&self) -> &[FileNumber] {
        self.1
    }

    fn finished(&self) -> &[FileNumber] {
        self.0
    }
}

impl<F> FileInventory for Pool<F> {
    fn present(&self) -> Vec<FileNumber> {
        let mut present = Vec::from([0, 1]);
        for slot in &self.0.borrow().slots {
            if let Slot::Holds(number) = slot {
                present.push(*number);
            }
        }
        present
    }
}

impl<F: FileLayer> FileLayer for Pool<F> {
    /// A numbered file's length is the pool's own record of its pool file, with no file
    /// call. A slot's, and one a refused call left unknown, is asked of the file.
    fn len(&mut self, file: FileNumber) -> Result<u64, FileRefusal> {
        let mut pool = self.0.borrow_mut();
        let (raw, shift) = pool.place(file)?;
        let slot = raw.wrapping_sub(FIRST) as usize;
        let known = slot < pool.lengths.len() && pool.unsure >> slot & 1 == 0;
        if known && !pool.seeded(Seed::AsksLength) {
            return Ok(pool.lengths[slot].saturating_sub(shift));
        }
        let length = pool.raw.len(raw)?;
        if let Some(held) = pool.lengths.get_mut(slot) {
            *held = length;
            pool.unsure &= !(1 << slot);
        }
        Ok(length.saturating_sub(shift))
    }

    fn read(&mut self, file: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
        let mut pool = self.0.borrow_mut();
        let (raw, shift) = pool.place(file)?;
        pool.raw.read(raw, at + shift, out)
    }

    fn write(&mut self, file: FileNumber, at: u64, mut bytes: &[u8]) -> Result<(), FileRefusal> {
        let mut pool = self.0.borrow_mut();
        let (raw, shift) = pool.place(file)?;
        let mut at = at + shift;
        let slot = raw.wrapping_sub(FIRST) as usize;
        if let Some(length) = pool.lengths.get_mut(slot) {
            *length = (*length).max(at + bytes.len() as u64);
        }
        loop {
            let cut = if bytes.len() > pool.piece && pool.seeded(Seed::UnalignedPieces) {
                pool.piece
            } else if bytes.len() > pool.piece {
                pool.piece - (at % UNIT as u64) as usize
            } else {
                bytes.len()
            };
            let wrote = pool.raw.write(raw, at, &bytes[..cut]);
            pool.moved(slot, wrote)?;
            bytes = &bytes[cut..];
            if bytes.is_empty() {
                return Ok(());
            }
            at += cut as u64;
        }
    }

    fn truncate(&mut self, file: FileNumber, length: u64) -> Result<(), FileRefusal> {
        let mut pool = self.0.borrow_mut();
        let (raw, shift) = pool.place(file)?;
        let slot = raw.wrapping_sub(FIRST) as usize;
        if let Some(held) = pool.lengths.get_mut(slot) {
            *held = length + shift;
        }
        let cut = pool.raw.truncate(raw, length + shift);
        pool.moved(slot, cut)
    }

    fn flush(&mut self, file: FileNumber) -> Result<(), FileRefusal> {
        let mut pool = self.0.borrow_mut();
        let (raw, _) = pool.place(file)?;
        pool.raw.flush(raw)
    }
}
