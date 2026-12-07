//! The catalogue (LLP 1183.006 B6): fixed-width rows sorted by handle, then the
//! named rectangles of every picture in layer pixels. Every row is checked when
//! the catalogue is read, so a lookup is a binary search that allocates nothing
//! and cannot be refused.
//!
//! The header, 28 bytes: `EXAC`, the version, three zero bytes, the rows, the
//! rectangles, a layer's size in pixels, and the layers of the nearest and the
//! linear array. A row, [`ROW`] bytes:
//!
//! | at | bytes | what |
//! |---|---|---|
//! | 0 | 8 | handle |
//! | 8 | 8 | the record's digest |
//! | 16 | 8 | its group's hash |
//! | 24 | 4 | the record's bytes |
//! | 28 | 1 | kind: 1 picture, 2 sound, 5 rigid model |
//! | 29 | 1 | place: 0 the nearest array, 1 the linear array, 2 its producer's own texture, 3 none (a sound) |
//! | 30 | 1 | sampling: 0 nearest, 1 linear |
//! | 31 | 1 | rectangles: 0 a grid, 1 named |
//! | 32 | 1 | border |
//! | 33 | 1 | keepers: the producers that keep it as their own texture, each an array (from 1 to [`KEPT`](crate::KEPT)'s count); zero for any other place |
//! | 34 | 2 | zero |
//! | 36 | 4 | layer, among its group's in its array, from zero (`u32::MAX` for its own texture) |
//! | 40 | 8 | origin in the layer, x and y |
//! | 48 | 8 | width and height; a sound's samples and channels; a model's vertices and indices |
//! | 56 | 8 | a grid's columns and rows; the first named rectangle and the count; a sound's rate and zero; a model's parts and materials |
//!
//! A named rectangle is a record's ([`RECT`] bytes), its place in layer pixels.
//! The rows of named rectangles take them in row order, each after the last.

use crate::record::{cell, product, put_rect, rect_from, sized, u32_at, u64_at};
use crate::record::{ReadSeed, Rect, Refused, Sampling, Seeded, RECT};
use crate::Kind;

pub const MAGIC: [u8; 4] = *b"EXAC";
pub const VERSION: u8 = 2;
pub const HEADER: usize = 28;
pub const ROW: usize = 64;

/// Where a picture is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// A layer of the array sampled nearest.
    Nearest = 0,
    /// A layer of the array sampled linearly.
    Linear = 1,
    /// Its producer's own texture, the size of the file: a tile atlas, a glyph set.
    Own = 2,
    /// Nowhere: a sound.
    Unplaced = 3,
}

/// How an entry is cut: a grid's columns and rows, its named rectangles in the
/// catalogue's table, or, for a sound, its rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cells {
    Grid([u32; 2]),
    Rects { first: u32, count: u32 },
    Sound { rate: u32 },
}

/// One row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entry {
    pub handle: u64,
    pub digest: u64,
    pub group: u64,
    pub bytes: u32,
    pub kind: Kind,
    pub place: Place,
    pub sampling: Sampling,
    pub border: u32,
    pub layer: u32,
    pub origin: [u32; 2],
    /// A picture's width and height; a sound's samples and channels.
    pub size: [u32; 2],
    pub cells: Cells,
    /// For a picture kept as its producer's own texture, the producers that
    /// keep it, each in an array of its own; zero for any other.
    pub keepers: u32,
}

/// A catalogue, checked whole when read. A picture's layer is its group's own,
/// numbered from zero in its array; a host maps a group's layers to the pool's
/// when the group arrives.
#[derive(Clone, Copy, Debug)]
pub struct Catalogue<'a> {
    rows: &'a [u8],
    rects: &'a [u8],
    /// A layer's size, and the nearest and the linear array's layers.
    pub layer: u32,
    pub pools: [u32; 2],
    seeds: Seeded,
}

impl<'a> Catalogue<'a> {
    /// Reads and checks a catalogue.
    pub fn read(bytes: &'a [u8]) -> Result<Catalogue<'a>, Refused> {
        read(bytes, Seeded::default())
    }

    /// [`read`](Self::read) with a check broken.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn read_seeded(bytes: &'a [u8], seed: ReadSeed) -> Result<Catalogue<'a>, Refused> {
        read(bytes, Seeded(Some(seed)))
    }

    /// A catalogue [`read`](Self::read) accepted before, taken without its
    /// checks; none for bytes too short to be one.
    pub(crate) fn checked(bytes: &'a [u8]) -> Option<Catalogue<'a>> {
        let [rows, rects, layer, nearest, linear] =
            [8, 12, 16, 20, 24].map(|at| bytes.get(at..at + 4).map_or(0, |_| u32_at(bytes, at)));
        let at = HEADER + rows as usize * ROW;
        Some(Catalogue {
            rows: bytes.get(HEADER..at)?,
            rects: bytes.get(at..at + rects as usize * RECT)?,
            layer,
            pools: [nearest, linear],
            seeds: Seeded::default(),
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len() / ROW
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The `i`th row, in handle order.
    pub fn entry(&self, i: usize) -> Option<Entry> {
        let row = self.rows.get(i.checked_mul(ROW)?..)?.get(..ROW)?;
        let words = |at: usize| u32_at(row, at);
        let kind = match row[28] {
            2 => Kind::Sound,
            5 => Kind::Model,
            6 => Kind::ModelPicture,
            _ => Kind::Picture,
        };
        let place = [Place::Nearest, Place::Linear, Place::Own, Place::Unplaced];
        let sampling = [Sampling::Nearest, Sampling::Linear][(row[30] & 1) as usize];
        let (a, b) = (words(56), words(60));
        let cells = match (kind, row[31]) {
            (Kind::Sound, _) => Cells::Sound { rate: a },
            (_, 0) => Cells::Grid([a, b]),
            _ => Cells::Rects { first: a, count: b },
        };
        Some(Entry {
            handle: u64_at(row, 0),
            digest: u64_at(row, 8),
            group: u64_at(row, 16),
            bytes: words(24),
            kind,
            place: place[(row[29] & 3) as usize],
            sampling,
            border: row[32].into(),
            keepers: row[33].into(),
            layer: words(36),
            origin: [words(40), words(44)],
            size: [words(48), words(52)],
            cells,
        })
    }

    /// The row of `handle`, by binary search.
    pub fn find(&self, handle: u64) -> Option<Entry> {
        self.search(handle, &mut 0)
    }

    /// [`find`](Self::find), adding the handles it compared to `compared`.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn find_counted(&self, handle: u64, compared: &mut u64) -> Option<Entry> {
        self.search(handle, compared)
    }

    fn search(&self, handle: u64, compared: &mut u64) -> Option<Entry> {
        let at = |i: usize| u64_at(self.rows, i * ROW);
        if self.seeds.has(ReadSeed::LinearScan) {
            let found = (0..self.len())
                .inspect(|_| *compared += 1)
                .find(|i| at(*i) == handle);
            return found.and_then(|i| self.entry(i));
        }
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            *compared += 1;
            match at(mid).cmp(&handle) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return self.entry(mid),
            }
        }
        None
    }

    /// An entry's `i`th rectangle, in layer pixels. An entry whose rectangles
    /// are outside this catalogue's table, as one from another catalogue may
    /// be, has none.
    pub fn rect(&self, e: &Entry, i: u32) -> Option<Rect> {
        match e.cells {
            Cells::Grid(cells) => cell(e.size, cells, e.border, e.origin, i),
            Cells::Rects { first, count } if i < count => {
                let at = (u64::from(first) + u64::from(i)) * RECT as u64;
                let at = usize::try_from(at).ok()?;
                match self.seeds.has(ReadSeed::RectsUnchecked) {
                    true => Some(rect_from(&self.rects[at..at + RECT])),
                    false => Some(rect_from(self.rects.get(at..at.checked_add(RECT)?)?)),
                }
            }
            _ => None,
        }
    }

    /// An entry's rectangle `frame`: by index, or by its name's key where the
    /// frame carries [`NAMED`](crate::NAMED). None past its last, or for a key
    /// no rectangle of the entry has.
    pub fn frame(&self, e: &Entry, frame: u32) -> Option<Rect> {
        if frame & crate::NAMED == 0 {
            return self.rect(e, frame);
        }
        let Cells::Rects { count, .. } = e.cells else {
            return None;
        };
        let key = frame & !crate::NAMED;
        (0..count)
            .filter_map(|i| self.rect(e, i))
            .find(|r| crate::key(r.name) == key)
    }

    /// [`frame`](Self::frame) with a grid's last row not compared: the seed
    /// of the check that a frame past its sheet draws the placeholder.
    pub(crate) fn unchecked(&self, e: &Entry, frame: u32) -> Option<Rect> {
        match e.cells {
            Cells::Grid([cols, rows]) => {
                let tall = [
                    e.size[0],
                    e.size[1] / rows.max(1) * (frame / cols.max(1) + 1),
                ];
                cell(
                    tall,
                    [cols, frame / cols.max(1) + 1],
                    e.border,
                    e.origin,
                    frame,
                )
            }
            _ => self.frame(e, frame),
        }
    }

    /// An entry's rectangle named `name`'s hash.
    pub fn named(&self, e: &Entry, name: u64) -> Option<Rect> {
        let Cells::Rects { first, count } = e.cells else {
            return None;
        };
        if u64::from(first) + u64::from(count) > (self.rects.len() / RECT) as u64 {
            return None;
        }
        (0..count)
            .filter_map(|i| self.rect(e, i))
            .find(|r| r.name == name)
    }
}

fn read(bytes: &[u8], seeds: Seeded) -> Result<Catalogue<'_>, Refused> {
    if bytes.len() < HEADER {
        return Err(Refused::Short);
    }
    if bytes[..4] != MAGIC {
        return Err(Refused::Magic);
    }
    if bytes[4] != VERSION && !seeds.has(ReadSeed::VersionUnchecked) {
        return Err(Refused::Version);
    }
    if bytes[5..8] != [0; 3] {
        return Err(Refused::Field);
    }
    let [rows, rects, layer, nearest, linear] = [8, 12, 16, 20, 24].map(|at| u32_at(bytes, at));
    let held = [rows, rects].map(|n| n as u64);
    let (row_bytes, rect_bytes) = (
        product(held[0], ROW as u64, seeds)?,
        product(held[1], RECT as u64, seeds)?,
    );
    let size = (HEADER as u64 + row_bytes).checked_add(rect_bytes);
    sized(bytes, size.ok_or(Refused::Overflow)?, seeds)?;
    let at = HEADER + row_bytes as usize;
    let catalogue = Catalogue {
        rows: &bytes[HEADER..at],
        rects: &bytes[at..at + rect_bytes as usize],
        layer,
        pools: [nearest, linear],
        seeds,
    };
    let (mut last, mut next_rect) = (None, 0u64);
    for i in 0..rows as usize {
        let row = &catalogue.rows[i * ROW..(i + 1) * ROW];
        let handle = u64_at(row, 0);
        if last.is_some_and(|l| l >= handle) && !seeds.has(ReadSeed::OrderUnchecked) {
            return Err(Refused::Order);
        }
        last = Some(handle);
        next_rect = check_row(&catalogue, row, next_rect, seeds)?;
    }
    match next_rect == u64::from(rects) {
        true => Ok(catalogue),
        false => Err(Refused::Rect),
    }
}

/// Checks a row, and returns the first rectangle the next row's may start at.
fn check_row(c: &Catalogue, row: &[u8], next: u64, seeds: Seeded) -> Result<u64, Refused> {
    let w = |at: usize| u32_at(row, at);
    let (kind, place, sampling, form) = (row[28], row[29], row[30], row[31]);
    let (border, keepers) = (row[32], row[33]);
    if row[34..36] != [0; 2] {
        return Err(Refused::Field);
    }
    let ([x, y], [width, height], [a, b]) = ([w(40), w(44)], [w(48), w(52)], [w(56), w(60)]);
    if kind == 6 {
        let Some(enc) = crate::model_picture::Encoding::from_byte(keepers) else {
            return Err(Refused::Field);
        };
        let valid = [place, sampling, form] == [3, 1, 0]
            && [x, y] == [0; 2]
            && width == height
            && crate::model_picture::CLASSES.contains(&width)
            && a == u32::BITS - width.leading_zeros()
            && b == 1
            && border <= 1
            && w(24) as usize == 16 + enc.chain_bytes(width);
        return if valid { Ok(next) } else { Err(Refused::Field) };
    }
    if kind == 5 {
        let size = 40
            + u64::from(width) * 36
            + u64::from(height) * 4
            + u64::from(a) * 48
            + u64::from(b) * 96;
        let valid = [place, sampling, form, border, keepers] == [3, 0, 0, 0, 0]
            && [w(36), x, y] == [0; 3]
            && width > 0
            && height > 0
            && height.is_multiple_of(3)
            && (1..=256).contains(&a)
            && (1..=65535).contains(&b)
            && size <= u64::from(w(24))
            && w(24) as usize <= crate::model::MAX_BYTES;
        return if valid { Ok(next) } else { Err(Refused::Field) };
    }
    let fields = match kind {
        1 => place <= 2 && sampling <= 1 && form <= 1,
        2 => {
            [place, sampling, form, border, keepers] == [3, 0, 0, 0, 0]
                && [w(36), x, y, b] == [0; 4]
        }
        _ => return Err(Refused::Kind),
    };
    if !fields {
        return Err(Refused::Field);
    }
    if width == 0 || height == 0 || (kind == 2 && a == 0) {
        return Err(Refused::Empty);
    }
    if kind == 2 {
        let channels_fit = (1..=2).contains(&height) && width.is_multiple_of(height);
        return match channels_fit || seeds.has(ReadSeed::ChannelsUnchecked) {
            true => Ok(next),
            false => Err(Refused::Samples),
        };
    }
    let decoded = crate::record::decoded_size(width, height, seeds)?;
    (decoded <= crate::PICTURE_BYTES)
        .then_some(())
        .ok_or(Refused::Overflow)?;
    let unchecked = seeds.has(ReadSeed::PlaceUnchecked);
    let within = |at: u32, n: u32, of: u32| u64::from(at) + u64::from(n) <= u64::from(of);
    let most = crate::KEPT.len() as u8;
    let placed = match place {
        2 => [w(36), x, y] == [u32::MAX, 0, 0] && border == 0 && (1..=most).contains(&keepers),
        p => {
            let pool = c.pools[p as usize];
            p == sampling
                && keepers == 0
                && w(36) < pool
                && within(x, width, c.layer)
                && within(y, height, c.layer)
        }
    };
    if !placed && !unchecked {
        return Err(Refused::Place);
    }
    if form == 0 {
        let fits =
            |n: u32, cells: u32| n.is_multiple_of(cells) && n / cells > 2 * u32::from(border);
        return match a > 0 && b > 0 && fits(width, a) && fits(height, b) {
            true => Ok(next),
            false => Err(Refused::Grid),
        };
    }
    let end = u64::from(a) + u64::from(b);
    if u64::from(a) != next || b == 0 || end > (c.rects.len() / RECT) as u64 {
        return Err(Refused::Rect);
    }
    for i in a..a + b {
        let r = &c.rects[i as usize * RECT..][..RECT];
        let [rx, ry, rw, rh] = [8, 12, 16, 20].map(|at| u32_at(r, at));
        let inside = |r0: u32, n: u32, p0: u32, of: u32| {
            r0 >= p0 && u64::from(r0) + u64::from(n) <= u64::from(p0) + u64::from(of)
        };
        if rw == 0 || rh == 0 || !inside(rx, rw, x, width) || !inside(ry, rh, y, height) {
            return Err(Refused::Rect);
        }
    }
    Ok(end)
}

/// A catalogue of `entries`, sorted by handle, and their named rectangles in
/// layer pixels, in the order the entries take them.
///
/// # Panics
/// Where the catalogue would not read back: the bake checks first.
pub fn write(layer: u32, pools: [u32; 2], entries: &[Entry], rects: &[Rect]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend([VERSION, 0, 0, 0]);
    let header = [
        entries.len() as u32,
        rects.len() as u32,
        layer,
        pools[0],
        pools[1],
    ];
    header.iter().for_each(|v| out.extend(v.to_le_bytes()));
    for e in entries {
        out.extend(e.handle.to_le_bytes());
        out.extend(e.digest.to_le_bytes());
        out.extend(e.group.to_le_bytes());
        out.extend(e.bytes.to_le_bytes());
        let (form, a, b) = match e.cells {
            Cells::Grid([a, b]) => (0, a, b),
            Cells::Rects { first, count } => (1, first, count),
            Cells::Sound { rate } => (0, rate, 0),
        };
        out.extend([e.kind as u8, e.place as u8, e.sampling as u8, form]);
        out.extend([e.border as u8, e.keepers as u8, 0, 0]);
        let words = [
            e.layer,
            e.origin[0],
            e.origin[1],
            e.size[0],
            e.size[1],
            a,
            b,
        ];
        words.iter().for_each(|v| out.extend(v.to_le_bytes()));
    }
    rects.iter().for_each(|r| put_rect(&mut out, r));
    if let Err(why) = Catalogue::read(&out) {
        panic!("a catalogue the reader refuses: {}", why.code());
    }
    out
}
