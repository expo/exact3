//! Immutable inline output. Positions are relative to the containing fragment.
use crate::*;
use std::{
    hash::{Hash, Hasher},
    ops::Range,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LineRecord {
    pub bytes: Range<usize>,
    pub source: Range<usize>,
    pub origin: LayoutPoint,
    pub height: LayoutUnit,
    /// The baseline relative to this line's top.
    pub baseline: LayoutUnit,
    pub used: LayoutUnit,
    pub forced: bool,
    pub glyphs: Vec<LineGlyph>,
    pub text_ranges: Vec<LineTextRange>,
    pub selection_extension: Option<LineSelectionExtension>,
    /// Scrollable inline start and end in fragment coordinates.
    pub inline_extent: [LayoutUnit; 2],
    pub atomics: Vec<LineAtomic>,
}

impl LineRecord {
    pub fn bounds(&self) -> LayoutRect {
        LayoutRect {
            x: self.origin.x,
            y: self.origin.y,
            width: self.used,
            height: self.height,
        }
    }
}

/// The end of a complete text fragment can extend past its last character's
/// caret. The signed advance extends the fragment toward its visual edge.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineSelectionExtension {
    pub source: Range<usize>,
    pub advance: LayoutUnit,
}

/// The selection interval of a source character with no painted glyph.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineTextRange {
    pub character: char,
    pub source: Range<usize>,
    /// Inline start and placed baseline.
    pub position: LayoutPoint,
    pub width: LayoutUnit,
}

#[derive(Clone, Debug)]
pub struct LineGlyph {
    pub glyph: Glyph,
    pub face: u32,
    pub source: Range<usize>,
    pub position: LayoutPoint,
}
impl LineGlyph {
    pub(crate) fn words(&self) -> [u32; 6] {
        [
            self.glyph.id,
            self.glyph.cluster,
            self.face,
            self.glyph.advance.to_bits(),
            self.glyph.x_offset.to_bits(),
            self.glyph.y_offset.to_bits(),
        ]
    }
}
impl PartialEq for LineGlyph {
    fn eq(&self, other: &Self) -> bool {
        self.words() == other.words()
            && self.source == other.source
            && self.position == other.position
    }
}
impl Eq for LineGlyph {}
impl Hash for LineGlyph {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        self.words().hash(hasher);
        self.source.hash(hasher);
        self.position.hash(hasher);
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineAtomic {
    pub node: NodeKey,
    pub source: Range<usize>,
    pub bounds: LayoutRect,
}

/// The hash a block's lines are interned under: each record's glyphs, then
/// its other fields, record by record, then their number. A producer adds
/// a line's glyphs as it writes them and the rest once the line is
/// complete, so publishing the block hashes no glyph or line again.
#[derive(Clone, Default)]
pub struct LinesHash {
    hasher: std::collections::hash_map::DefaultHasher,
    lines: usize,
    /// The glyphs of the next record already added.
    glyphs: usize,
}
impl LinesHash {
    pub fn of(records: &[LineRecord]) -> Self {
        let mut hash = Self::default();
        records.iter().for_each(|record| hash.add(record));
        hash
    }
    /// The glyphs of `record`, the next to be added, that are not yet:
    /// written glyphs do not change.
    pub fn add_glyphs(&mut self, record: &LineRecord) {
        for glyph in &record.glyphs[self.glyphs..] {
            glyph.hash(&mut self.hasher);
        }
        self.glyphs = record.glyphs.len();
    }
    /// The complete `record`.
    pub fn add(&mut self, record: &LineRecord) {
        self.add_glyphs(record);
        let LineRecord {
            bytes,
            source,
            origin,
            height,
            baseline,
            used,
            forced,
            glyphs,
            text_ranges,
            selection_extension,
            inline_extent,
            atomics,
        } = record;
        let h = &mut self.hasher;
        glyphs.len().hash(h);
        (bytes, source, origin, height, baseline, used, forced).hash(h);
        (text_ranges, selection_extension, inline_extent, atomics).hash(h);
        self.lines += 1;
        self.glyphs = 0;
    }
    /// The complete records added so far.
    pub fn lines(&self) -> usize {
        self.lines
    }
    pub fn is_empty(&self) -> bool {
        self.lines == 0 && self.glyphs == 0
    }
    pub fn finish(&self) -> u64 {
        let mut hasher = self.hasher.clone();
        hasher.write_usize(self.lines);
        hasher.finish()
    }
}

/// An arena without an inline producer never constructs this table.
pub(crate) trait LineTable {
    fn insert(&mut self, records: Vec<LineRecord>, hash: u64) -> u32;
    fn records(&self, id: u32) -> Option<std::rc::Rc<Vec<LineRecord>>>;
    fn retain(&mut self, id: u32);
    fn release(&mut self, id: u32);
}
impl LineTable for crate::space::Interner<Vec<LineRecord>> {
    fn insert(&mut self, records: Vec<LineRecord>, hash: u64) -> u32 {
        self.intern_hashed(records, hash)
    }
    fn records(&self, id: u32) -> Option<std::rc::Rc<Vec<LineRecord>>> {
        self.shared(id)
    }
    fn retain(&mut self, id: u32) {
        self.retain(id);
    }
    fn release(&mut self, id: u32) {
        self.release(id);
    }
}
