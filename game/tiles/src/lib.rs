//! Paged tile layers with atlas pictures derived from changed chunks (LLP 1183.000 C1).
#![forbid(unsafe_code)]
mod kept;
mod picture;
mod query;
use exact_game_core::{components, Data, PagedMap, PagedResource};
pub use kept::PictureTiles;
pub use picture::{chunk_report, ChunkReport, ReportIndex, TileLayer, TileLook, Tiles};
pub use query::{Obstacles, TileHit};

pub const SOLID: u8 = 1;
pub const ONE_WAY: u8 = 2;
pub const FLIP_X: u8 = 4;
pub const FLIP_Y: u8 = 8;
pub const CHUNK: i32 = 8;
/// An atlas tile (one-based, zero invisible) and collision/flip flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Cell {
    pub tile: u16,
    pub flags: u8,
}
impl Cell {
    pub const EMPTY: Self = Self { tile: 0, flags: 0 };
}
/// Inclusive lower and exclusive upper cell coordinates; y increases upward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub min: [i32; 2],
    pub max: [i32; 2],
}
impl Rect {
    fn check(self) {
        assert!(
            self.min[0] <= self.max[0] && self.min[1] <= self.max[1],
            "E0401"
        );
    }
    pub fn cells(self) -> impl Iterator<Item = [i32; 2]> {
        self.check();
        (self.min[1]..self.max[1])
            .flat_map(move |y| (self.min[0]..self.max[0]).map(move |x| [x, y]))
    }
}
/// Sparse 8 by 8 chunks, allocated at written coordinates. Missing cells are empty.
#[derive(Clone, Default, PartialEq, Data)]
pub struct Layer {
    chunks: PagedMap<[i32; 2], [Cell; 64]>,
}
components! { resources: [Layer], looks: [TileLayer], }
impl PagedResource for Layer {
    fn paged_difference(&self, other: &Self) -> Option<exact_game_core::PagedDifference> {
        self.chunks.first_difference(&other.chunks, vec![0])
    }

    fn paged_hash(&self, cached: bool) -> u64 {
        self.digest(cached)
    }
}
impl Layer {
    /// Visits differing or missing chunks in coordinate order, independently of history.
    pub fn changes(&self, before: &Self, visit: impl FnMut([i32; 2])) {
        self.chunks.changes(&before.chunks, visit);
    }
    #[cfg(debug_assertions)]
    pub fn seed_identity_equality(&mut self) {
        self.chunks.inject(exact_game_core::MapFault::IdentityEq);
    }
    fn locate([x, y]: [i32; 2]) -> ([i32; 2], usize) {
        (
            [x.div_euclid(CHUNK), y.div_euclid(CHUNK)],
            (y.rem_euclid(CHUNK) * CHUNK + x.rem_euclid(CHUNK)) as usize,
        )
    }
    pub fn get(&self, cell: [i32; 2]) -> Cell {
        let (chunk, at) = Self::locate(cell);
        self.chunks
            .get(&chunk)
            .map_or(Cell::EMPTY, |cells| cells[at])
    }
    /// Writes one cell; setting its current value makes no mark.
    pub fn set(&mut self, cell: [i32; 2], value: Cell) {
        assert!(
            value.flags & !(SOLID | ONE_WAY | FLIP_X | FLIP_Y) == 0,
            "E0402"
        );
        let (chunk, at) = Self::locate(cell);
        let mut cells = self
            .chunks
            .get(&chunk)
            .copied()
            .unwrap_or([Cell::EMPTY; 64]);
        if cells[at] == value {
            return;
        }
        cells[at] = value;
        self.chunks.insert(chunk, cells);
    }
    pub fn fill(&mut self, rect: Rect, cell: Cell) {
        for at in rect.cells() {
            self.set(at, cell);
        }
    }
    pub fn rectangle(&self, rect: Rect) -> impl Iterator<Item = ([i32; 2], Cell)> + '_ {
        self.rectangle_read(rect, false, || {})
    }
    fn rectangle_read<'a>(
        &'a self,
        rect: Rect,
        repeat: bool,
        mut resolved: impl FnMut() + 'a,
    ) -> impl Iterator<Item = ([i32; 2], Cell)> + 'a {
        let mut band = None;
        let mut chunks = Vec::new();
        rect.cells().map(move |at| {
            let (key, cell) = Self::locate(at);
            if band != Some(key[1]) {
                band = Some(key[1]);
                chunks.clear();
            }
            let column = (key[0] - rect.min[0].div_euclid(CHUNK)) as usize;
            if column == chunks.len() {
                resolved();
                chunks.push(self.chunks.get(&key));
            } else if repeat {
                resolved();
                chunks[column] = self.chunks.get(&key);
            }
            (at, chunks[column].map_or(Cell::EMPTY, |cells| cells[cell]))
        })
    }
    #[cfg(debug_assertions)]
    pub fn rectangle_work(&self, rect: Rect, repeat: bool) -> (Vec<([i32; 2], Cell)>, u64) {
        let mut resolutions = 0;
        let cells = self
            .rectangle_read(rect, repeat, || resolutions += 1)
            .collect();
        (cells, resolutions)
    }
    pub fn solid_at(&self, cell: [i32; 2]) -> bool {
        self.get(cell).flags & SOLID != 0 && self.get(cell).flags & ONE_WAY == 0
    }
    /// Whether a one-way platform occupies this cell, independent of approach direction.
    pub fn platform_at(&self, cell: [i32; 2]) -> bool {
        self.get(cell).flags & ONE_WAY != 0
    }
    pub fn chunks(&self) -> usize {
        self.chunks.len()
    }
    pub fn digest(&self, cached: bool) -> u64 {
        self.chunks.digest(cached)
    }
    /// Reads top row first. Refuses ragged rows, unknown characters, duplicate legend characters or coordinate overflow.
    pub fn from_text(
        origin: [i32; 2],
        text: &str,
        legend: &[(char, Cell)],
    ) -> Result<Self, TextError> {
        for (i, (ch, cell)) in legend.iter().enumerate() {
            if *ch == '\n'
                || *ch == '\r'
                || cell.flags & !15 != 0
                || legend[..i].iter().any(|(other, _)| other == ch)
            {
                return Err(TextError::Legend);
            }
        }
        let lines: Vec<_> = text.lines().collect();
        let height = i32::try_from(lines.len()).map_err(|_| TextError::Extent)?;
        let width = i32::try_from(lines.first().map_or(0, |line| line.chars().count()))
            .map_err(|_| TextError::Extent)?;
        origin[0].checked_add(width).ok_or(TextError::Extent)?;
        origin[1].checked_add(height).ok_or(TextError::Extent)?;
        let mut out = Self::default();
        for (row, line) in lines.iter().enumerate() {
            if line.chars().count() != width as usize {
                return Err(TextError::Ragged);
            }
            for (column, ch) in line.chars().enumerate() {
                let cell = legend
                    .iter()
                    .find(|(key, _)| *key == ch)
                    .ok_or(TextError::Unknown)?
                    .1;
                out.set(
                    [
                        origin[0] + column as i32,
                        origin[1] + height - 1 - row as i32,
                    ],
                    cell,
                );
            }
        }
        Ok(out)
    }
    /// Writes top row first; refuses any cell the legend cannot spell.
    pub fn to_text(&self, rect: Rect, legend: &[(char, Cell)]) -> Result<String, TextError> {
        rect.check();
        let mut out = String::new();
        for y in (rect.min[1]..rect.max[1]).rev() {
            if !out.is_empty() {
                out.push('\n');
            }
            for x in rect.min[0]..rect.max[0] {
                let cell = self.get([x, y]);
                out.push(
                    legend
                        .iter()
                        .find(|(_, value)| *value == cell)
                        .ok_or(TextError::Unknown)?
                        .0,
                );
            }
        }
        Ok(out)
    }
    /// The retained 8 by 8 cell chunks for consumers comparing saved layers.
    /// Borrowing the map permits reads and keeps all writes on the layer.
    #[inline]
    pub fn chunk_map(&self) -> &PagedMap<[i32; 2], [Cell; 64]> {
        &self.chunks
    }
}
/// Text refusal: correct the legend, rectangular rows, cell spelling or coordinate extent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextError {
    Legend,
    Ragged,
    Unknown,
    Extent,
}

pub use query::{crosses_top, HALF_DEPTH};
