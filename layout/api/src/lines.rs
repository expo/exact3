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

/// An arena without an inline producer never constructs this table.
pub(crate) trait LineTable {
    fn insert(&mut self, records: Vec<LineRecord>) -> u32;
    fn records(&self, id: u32) -> Option<std::rc::Rc<Vec<LineRecord>>>;
    fn retain(&mut self, id: u32);
    fn release(&mut self, id: u32);
}
impl LineTable for crate::space::Interner<Vec<LineRecord>> {
    fn insert(&mut self, records: Vec<LineRecord>) -> u32 {
        self.intern(records)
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
