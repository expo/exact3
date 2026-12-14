//! Pictures as a host holds them (LLP 1183.006 B6 to B8).
//!
//! - **The shelf** ([`Shelf`]): the catalogue, whether the `start` group has
//!   arrived, and where each picture kept as its producer's own texture is
//!   written ([`Owned`]), shared by the producers that draw pictures by handle
//!   and the host that writes them. It holds no pixel: the producer keeps a
//!   layer's.
//! - **Arrival** ([`Arrival`]): each record of the `start` group, given by its
//!   digest, is checked against it and opened with the reader; then its rows are
//!   decoded in the catalogue's order, a row at a time, into one staging buffer
//!   and written into its layer, or into the texture a producer keeps it in, at
//!   most a bound of bytes a step. A record is dropped once its rows are
//!   written.
//!
//! Where a step's writes are split depends on the records and the bound alone,
//! never on when a record came: what a host draws first is the same on every host.

use crate::catalogue::{Catalogue, Entry, Place};
use crate::record::{self, PictureRecord, ReadSeed, Rect, Refused, Sampling, Seeded};
use exact_game_core::data::{fnv1a, Hasher};
use std::cell::RefCell;
use std::rc::Rc;

/// The `start` group's hash: a handle is in it unless its settings say otherwise.
pub const START: u64 = fnv1a(b"start");

/// The catalogue, checked, whether `start` has arrived, and the pictures
/// producers keep as their own; cloned, it is shared.
#[derive(Clone, Default)]
pub struct Shelf(Rc<RefCell<Shelved>>);

#[derive(Default)]
struct Shelved {
    catalogue: Vec<u8>,
    arrived: bool,
    owned: Vec<Owned>,
    seeds: Seeded,
}

/// A picture kept as its producer's own texture (a tile atlas, a glyph set):
/// the array of one layer of `size` pixels its producer registered as `name`,
/// which the picture fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owned {
    pub handle: u64,
    pub name: &'static str,
    pub size: [u32; 2],
}

/// The names of the arrays pictures are kept in, one an array, in the order
/// producers ask for them ([`Shelf::keep`]): a renderer's arrays have one name
/// each, and every producer of a renderer shares its shelf.
pub const KEPT: [&str; 8] = [
    "kept.0", "kept.1", "kept.2", "kept.3", "kept.4", "kept.5", "kept.6", "kept.7",
];

/// A picture's rectangle as the catalogue places it: where (an array, or its
/// producer's own texture), how it is sampled, its layer, and the rectangle in
/// layer pixels with its name's hash and its pivot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub place: Place,
    pub sampling: Sampling,
    pub layer: u32,
    pub rect: Rect,
}

/// Where a picture's rectangle is drawn from in an array: its sampling, its
/// layer and the rectangle `[x, y, width, height]` in layer pixels.
pub type Placed = (Sampling, u32, [u32; 4]);

impl Shelf {
    /// Whether every picture of the start group has been written.
    pub fn ready(&self) -> bool {
        self.0.borrow().arrived
    }

    /// A layer's side and the nearest and the linear array's layers, once a
    /// catalogue is shelved.
    pub fn arrays(&self) -> Option<(u32, [u32; 2])> {
        let c = Catalogue::checked(&self.0.borrow().catalogue).map(|c| (c.layer, c.pools));
        c
    }

    /// The catalogue's row of `picture`, whether or not it has arrived: what a
    /// producer that keeps a picture as its own texture is made from.
    pub fn entry(&self, picture: u64) -> Option<Entry> {
        let s = self.0.borrow();
        Catalogue::checked(&s.catalogue)?.find(picture)
    }

    /// Catalogue rows for registration, in handle order. No record is required
    /// to reserve its geometry or texture place.
    pub fn entries(&self) -> Vec<Entry> {
        let s = self.0.borrow();
        Catalogue::checked(&s.catalogue).map_or_else(Vec::new, |c| {
            (0..c.len()).filter_map(|i| c.entry(i)).collect()
        })
    }

    /// Names the array a producer keeps `handle`, of `size` pixels, in as its
    /// own texture: the picture is written into it as it arrives, and into
    /// every other array a producer keeps it in. A producer asks as it is
    /// added to a renderer, once for each picture it keeps.
    ///
    /// # Panics
    /// Past [`KEPT`]'s arrays on one shelf; and, in a development build, past
    /// the keepers the picture's catalogue row states, which the bake's ledger
    /// counts.
    pub fn keep(&self, handle: u64, size: [u32; 2]) -> &'static str {
        let mut s = self.0.borrow_mut();
        let Some(&name) = KEPT.get(s.owned.len()) else {
            panic!("more pictures are kept as producers' own textures than there are arrays for them (8): bake tiles drawn together into one atlas, and glyph sets into one picture");
        };
        // The producers a game adds are its code, the same in every build: a
        // development build refuses a keeper the settings do not state.
        #[cfg(debug_assertions)]
        {
            let keepers = Catalogue::checked(&s.catalogue)
                .and_then(|c| c.find(handle))
                .map_or(0, |e| e.keepers);
            let kept = s.owned.iter().filter(|o| o.handle == handle).count() as u32;
            if kept >= keepers && !s.seeds.has(ReadSeed::KeepersUnchecked) {
                panic!("the picture {handle:#018x} is kept by more producers than its settings state ({keepers}), each an array the bake's ledger counts: write `keepers {}` beside its `tiles` or `glyphs`", kept + 1);
            }
        }
        s.owned.push(Owned { handle, name, size });
        name
    }

    /// Every array a picture is kept in, in the order they were named.
    pub fn kept(&self) -> Vec<Owned> {
        self.0.borrow().owned.clone()
    }

    /// The arrays `handle` is kept in, in the order they were named.
    pub fn owners(&self, handle: u64) -> Vec<Owned> {
        let s = self.0.borrow();
        s.owned
            .iter()
            .filter(|o| o.handle == handle)
            .copied()
            .collect()
    }

    /// Whether `seed` is planted: never, outside a development build.
    #[doc(hidden)]
    pub fn seeded(&self, seed: ReadSeed) -> bool {
        self.0.borrow().seeds.has(seed)
    }

    /// Finding with a check broken.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed(&self, seed: ReadSeed) {
        self.0.borrow_mut().seeds = Seeded(Some(seed));
    }

    /// Rectangle `frame` of `picture` as the catalogue places it, once every
    /// record of `start` has arrived and been written: by index, or by a name's
    /// key ([`Rectangle::frame`](crate::Rectangle::frame)). None for a picture
    /// not arrived or not in the catalogue, a frame past its last, or a key no
    /// rectangle of it has: the look then draws its placeholder.
    pub fn find(&self, picture: u64, frame: u32) -> Option<Found> {
        let s = self.0.borrow();
        let c = Catalogue::checked(&s.catalogue)?;
        let e = c.find(picture).filter(|e| s.arrived && e.group == START)?;
        let rect = match s.seeds.has(ReadSeed::FrameUnchecked) {
            true => c.unchecked(&e, frame),
            false => c.frame(&e, frame),
        }?;
        let (mut place, sampling, layer) = (e.place, e.sampling, e.layer);
        if s.seeds.has(ReadSeed::OwnAsArray) {
            place = Place::Nearest;
        }
        Some(Found {
            place,
            sampling,
            layer,
            rect,
        })
    }

    /// [`find`](Self::find) for a picture in an array; none for one elsewhere,
    /// and the look then draws its placeholder.
    pub fn placed(&self, picture: u64, frame: u32) -> Option<Placed> {
        let f = self
            .find(picture, frame)
            .filter(|f| f.place <= Place::Linear)?;
        let r = f.rect;
        Some((f.sampling, f.layer, [r.x, r.y, r.w, r.h]))
    }
}

/// One record `start` waits for: its catalogue row and, once given, its bytes.
struct Wanted {
    entry: Entry,
    bytes: Option<Vec<u8>>,
}

/// Where a step writes rows: a layer of the array a picture's sampling names, or
/// the array a producer keeps a picture in as its own ([`Owned`]), by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Array(Sampling, u32),
    Own(&'static str),
}

/// Where a step writes rows: the target, the rectangle in its pixels, and the
/// rows.
pub type Write<'a> = &'a mut dyn FnMut(Target, [u32; 4], &[u8]);

/// A refusal of arrival: why, and the handle whose record it was.
pub type Missed = (Refused, u64);

// Only a model group's constructor links the reader for rigid records and their mip chains.
type ModelReader = fn(&mut Arrival, &[usize], Vec<u8>) -> Result<(), Missed>;

/// The arrival of `start`'s pictures (B7, B8).
pub struct Arrival {
    shelf: Shelf,
    wanted: Vec<Wanted>,
    at: usize,
    row: u32,
    staging: Vec<u8>,
    above: Vec<u8>,
    bound: u32,
    seeds: Seeded,
    model_reader: Option<ModelReader>,
    sealed: bool,
    /// Rows decoded, for a check that a steady frame does no asset work.
    #[doc(hidden)]
    pub rows: u64,
    /// Indices and rectangles a check of a record's data visited, for a check
    /// that each record's is checked once.
    #[doc(hidden)]
    pub visits: u64,
}

/// Whether record `p`, `len` bytes, is the picture row `e` of `c` places: its
/// bytes, size, sampling, border and every rectangle, the record's moved by the
/// row's origin. Returns the rectangles compared.
fn alike(c: &Catalogue, e: &Entry, p: &PictureRecord, len: usize) -> Option<u64> {
    let moved = |r: Rect| Rect {
        x: r.x.saturating_add(e.origin[0]),
        y: r.y.saturating_add(e.origin[1]),
        ..r
    };
    let same = len == e.bytes as usize
        && [p.width, p.height] == e.size
        && (p.sampling, p.border) == (e.sampling, e.border);
    let rects = (0..=p.frames()).all(|i| c.rect(e, i) == p.rect(i).map(moved));
    (same && rects).then_some(u64::from(p.frames()) + 1)
}

/// The staging a step writes rows into: the largest picture, or the bound.
fn staging(wanted: &[Wanted], bound: u32) -> Vec<u8> {
    let most = wanted
        .iter()
        .map(|w| pitch(&w.entry) * w.entry.size[1] as usize);
    vec![0; most.max().unwrap_or(0).min(bound as usize)]
}

/// A row of `bytes` four bytes a pixel, in a step's staging.
fn pitch(e: &Entry) -> usize {
    e.size[0] as usize * 4
}

impl Arrival {
    /// Checks `catalogue` and shelves it: arrival then waits for each picture of
    /// `start` placed in an array, in the catalogue's order, writing at most
    /// `bound` bytes a step.
    pub fn begin(shelf: &Shelf, catalogue: Vec<u8>, bound: u32) -> Result<Arrival, Refused> {
        let c = Catalogue::read(&catalogue)?;
        let entries = (0..c.len()).filter_map(|i| c.entry(i));
        let wanted: Vec<Wanted> = entries
            .filter(|e| e.group == START && e.place <= Place::Own)
            .map(|entry| Wanted { entry, bytes: None })
            .collect();
        let widest = wanted.iter().map(|w| pitch(&w.entry)).max().unwrap_or(0);
        let staging = staging(&wanted, bound);
        let mut s = shelf.0.borrow_mut();
        (s.catalogue, s.arrived) = (catalogue, false);
        drop(s);
        Ok(Arrival {
            shelf: shelf.clone(),
            wanted,
            at: 0,
            row: 0,
            staging,
            above: Vec::with_capacity(widest),
            bound,
            seeds: Seeded::default(),
            rows: 0,
            visits: 0,
            model_reader: None,
            sealed: false,
        })
    }

    /// A rigid model group's arrival, with picture dependencies discovered from
    /// its checked records. It shares digest checks and catalogue placement with
    /// picture arrival. Records are taken in handle order after all are present.
    pub fn models(
        shelf: &Shelf,
        catalogue: Vec<u8>,
        group: u64,
        bound: u32,
    ) -> Result<Self, Refused> {
        if bound < 256 {
            return Err(Refused::Bound);
        }
        let c = Catalogue::read(&catalogue)?;
        let wanted = (0..c.len())
            .filter_map(|i| c.entry(i))
            .filter(|e| e.group == group && e.kind == crate::Kind::Model)
            .map(|entry| Wanted { entry, bytes: None })
            .collect();
        shelf.0.borrow_mut().catalogue = catalogue;
        Ok(Self {
            shelf: shelf.clone(),
            wanted,
            at: 0,
            row: 0,
            staging: vec![],
            above: vec![],
            bound,
            seeds: Seeded::default(),
            rows: 0,
            visits: 0,
            model_reader: Some(Self::model_record),
            sealed: false,
        })
    }

    /// Takes the next checked model or mip record once the whole dependency set
    /// is present. The producer transfers its bytes under the arrival bound.
    pub fn take_record(&mut self) -> Option<(Entry, Vec<u8>)> {
        self.model_reader?;
        if !self.sealed {
            if self.wanted.iter().any(|w| w.bytes.is_none()) {
                return None;
            }
            self.sealed = true;
        }
        let row = self.wanted.get_mut(self.at)?;
        let bytes = row.bytes.take()?;
        self.at += 1;
        Some((row.entry, bytes))
    }

    pub fn is_complete(&self) -> bool {
        self.at == self.wanted.len()
    }

    /// Arrival with a check broken.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seed(&mut self, seed: ReadSeed) {
        self.seeds = Seeded(Some(seed));
        if seed == ReadSeed::WrittenWhole {
            self.staging = staging(&self.wanted, u32::MAX);
        }
    }

    /// The bytes a step writes, at most.
    pub fn bound(&mut self, bytes: u32) {
        (self.bound, self.staging) = (
            bytes,
            if self.model_reader.is_some() {
                vec![]
            } else {
                staging(&self.wanted, bytes)
            },
        );
    }

    /// The digests of the records not yet given, in the order they are written.
    pub fn wanted(&self) -> impl Iterator<Item = u64> + '_ {
        let waiting = self.wanted[self.at..].iter().filter(|w| w.bytes.is_none());
        waiting.map(|w| w.entry.digest)
    }

    /// Gives the record whose digest is `digest`: refused where its bytes do not
    /// hash to it, the reader refuses it, or it is not the picture a row that
    /// names it places, with that row's handle; nothing is taken then. A record
    /// no row waits for is ignored. Its data is checked here, once.
    pub fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Missed> {
        let waits = |w: &Wanted| w.entry.digest == digest && w.bytes.is_none();
        let rows: Vec<usize> = (self.at..self.wanted.len())
            .filter(|&i| waits(&self.wanted[i]))
            .collect();
        let Some(&first) = rows.first() else {
            return Ok(());
        };
        let refused = |why| (why, self.wanted[first].entry.handle);
        let mut h = Hasher::new();
        h.bytes(&bytes);
        if h.finish() != digest && !self.seeds.has(ReadSeed::DigestUnchecked) {
            return Err(refused(Refused::Digest));
        }
        if let Some(read) = self.model_reader {
            return read(self, &rows, bytes);
        }
        let p = record::opened(&bytes, Seeded::default()).map_err(refused)?;
        let mut visits = p.data(Seeded::default()).map_err(refused)?;
        let shelf = self.shelf.0.borrow();
        let c = Catalogue::checked(&shelf.catalogue).ok_or(refused(Refused::Unlike))?;
        for &i in &rows {
            let e = &self.wanted[i].entry;
            visits += alike(&c, e, &p, bytes.len()).ok_or((Refused::Unlike, e.handle))?;
        }
        drop(shelf);
        self.visits += visits;
        for &i in &rows {
            self.wanted[i].bytes = Some(bytes.clone());
        }
        Ok(())
    }

    /// The handle of the first record not given: a host that cannot fetch it
    /// refuses arrival with it ([`Refused::Absent`]).
    pub fn missing(&self) -> Option<u64> {
        let waiting = self.wanted[self.at..].iter().find(|w| w.bytes.is_none());
        waiting.map(|w| w.entry.handle)
    }

    /// Writes rows of the records given, in order, until `bound` bytes are
    /// written or the next record has not come: `write` takes where they go,
    /// the rectangle there and its rows. True once every record of `start` is
    /// written; the shelf then says so.
    pub fn step(&mut self, write: Write<'_>) -> Result<bool, Missed> {
        if self.model_reader.is_some() {
            return Err((Refused::Kind, 0));
        }
        let whole = self.seeds.has(ReadSeed::WrittenWhole);
        let mut room = [self.bound as usize, usize::MAX][usize::from(whole)];
        while let Some(w) = self.wanted.get(self.at) {
            let Some(bytes) = &w.bytes else { break };
            let (e, n) = (w.entry, pitch(&w.entry));
            let refused = |why| (why, e.handle);
            let record = record::opened(bytes, Seeded::default()).map_err(refused)?;
            if self.seeds.has(ReadSeed::CheckedEachStep) {
                self.visits += record.data(Seeded::default()).map_err(refused)?;
            }
            // A picture its producers keep is written into each of their
            // arrays, and each write counts against the bound.
            let mut owners = vec![];
            if e.place == Place::Own {
                let shelf = self.shelf.0.borrow();
                owners.extend(shelf.owned.iter().filter(|o| o.handle == e.handle).copied());
                if shelf.seeds.has(ReadSeed::FirstOwnerOnly) {
                    owners.truncate(1);
                }
                if shelf.seeds.has(ReadSeed::OwnSkipped) {
                    owners.clear();
                }
            }
            let n = n * owners.len().max(1);
            let rows = (room / n).min((e.size[1] - self.row) as usize) as u32;
            if rows == 0 {
                if room == self.bound as usize || whole {
                    return Err((Refused::Bound, e.handle));
                }
                break;
            }
            let staging = &mut self.staging[..rows as usize * pitch(&e)];
            for (i, out) in staging.chunks_exact_mut(pitch(&e)).enumerate() {
                let y = self.row + i as u32;
                let above = (y > 0).then_some(&self.above[..]);
                record.row_into(y, above, out).map_err(refused)?;
                self.above.clear();
                self.above.extend_from_slice(out);
            }
            self.rows += u64::from(rows);
            let rect = [e.origin[0], e.origin[1] + self.row, e.size[0], rows];
            match e.place {
                // A picture no producer keeps is written nowhere.
                Place::Own => owners
                    .iter()
                    .for_each(|o| write(Target::Own(o.name), rect, staging)),
                _ => write(Target::Array(e.sampling, e.layer), rect, staging),
            }
            (room, self.row) = (room - rows as usize * n, self.row + rows);
            if self.row == e.size[1] {
                (self.wanted[self.at].bytes, self.at, self.row) = (None, self.at + 1, 0);
            }
        }
        let done = self.at == self.wanted.len();
        self.shelf.0.borrow_mut().arrived = done;
        Ok(done)
    }
}

impl Arrival {
    fn model_record(&mut self, rows: &[usize], bytes: Vec<u8>) -> Result<(), Missed> {
        let first = self.wanted[rows[0]].entry;
        let refused = |why| (why, first.handle);
        let (size, cells, visits, dependencies) = match first.kind {
            crate::Kind::Model => {
                let m = crate::model::ModelRecord::read(&bytes).map_err(refused)?;
                let n = m.counts();
                let shelf = self.shelf.0.borrow();
                let c = Catalogue::checked(&shelf.catalogue).ok_or(refused(Refused::Unlike))?;
                (
                    [n[0], n[1]],
                    crate::Cells::Grid([n[2], n[3]]),
                    u64::from(n[0]) + u64::from(n[1]),
                    model_pictures(&m, &c).map_err(refused)?,
                )
            }
            crate::Kind::ModelPicture => {
                let p = crate::model_picture::Mips::read(&bytes).map_err(refused)?;
                if first.border != u32::from(p.srgb) || first.keepers != p.encoding as u32 {
                    return Err(refused(Refused::Unlike));
                }
                ([p.size; 2], crate::Cells::Grid([p.levels(), 1]), 0, vec![])
            }
            _ => return Err(refused(Refused::Kind)),
        };
        for &i in rows {
            let e = self.wanted[i].entry;
            if e.kind != first.kind
                || e.border != first.border
                || e.keepers != first.keepers
                || e.size != size
                || e.cells != cells
                || e.bytes as usize != bytes.len()
            {
                return Err((Refused::Unlike, e.handle));
            }
        }
        self.visits += visits;
        // Only additional handles for the same digest need their own copy.
        for &i in &rows[1..] {
            self.wanted[i].bytes = Some(bytes.clone());
        }
        self.wanted[rows[0]].bytes = Some(bytes);
        for entry in dependencies {
            let key = |e: &Entry| (e.kind != crate::Kind::Model, e.handle);
            if let Err(i) = self
                .wanted
                .binary_search_by_key(&key(&entry), |w| key(&w.entry))
            {
                self.wanted.insert(i, Wanted { entry, bytes: None });
            }
        }
        Ok(())
    }
}

#[path = "animated_arrival.rs"]
mod animated;

fn model_pictures(
    record: &crate::model::ModelRecord<'_>,
    catalogue: &Catalogue<'_>,
) -> Result<Vec<Entry>, Refused> {
    let counts = record.counts();
    let mut pictures = Vec::with_capacity(counts[5] as usize);
    for i in 0..counts[5] {
        let entry = catalogue
            .find(record.picture(i).ok_or(Refused::Index)?)
            .ok_or(Refused::Absent)?;
        if entry.kind != crate::Kind::ModelPicture {
            return Err(Refused::Kind);
        }
        pictures.push(entry);
    }
    for i in 0..counts[3] {
        let material = record.material(i).ok_or(Refused::Index)?;
        for (slot, [picture, _]) in material.pictures.into_iter().enumerate() {
            if picture != crate::model::NONE
                && pictures[picture as usize].border != u32::from(matches!(slot, 0 | 3))
            {
                return Err(Refused::Unlike);
            }
        }
    }
    Ok(pictures)
}
