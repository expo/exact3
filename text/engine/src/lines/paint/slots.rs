use super::alignment::{Attachment, Extent};
use alloc::vec::Vec;
use exact_layout::{FontId, Glyph, VerticalAlign};

pub(super) const NO_GLYPH: u32 = u32::MAX;
const GLYPH_CHUNK_SHIFT: u32 = 12;
const GLYPH_CHUNK_LEN: usize = 1 << GLYPH_CHUNK_SHIFT;
const GLYPH_CHUNK_MASK: usize = GLYPH_CHUNK_LEN - 1;

#[derive(Clone, Copy)]
pub(super) struct SlotGlyphList {
    pub(super) head: u32,
    pub(super) tail: u32,
}

impl Default for SlotGlyphList {
    fn default() -> Self {
        Self {
            head: NO_GLYPH,
            tail: NO_GLYPH,
        }
    }
}

impl SlotGlyphList {
    #[inline]
    pub(super) fn is_empty(self) -> bool {
        self.head == NO_GLYPH
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        self.head = NO_GLYPH;
        self.tail = NO_GLYPH;
    }
}

/// Chunked overflow storage for clusters that produce more than one glyph.
#[derive(Default)]
pub(super) struct SlotGlyphs {
    chunks: Vec<Vec<(Glyph, u32)>>,
}

impl SlotGlyphs {
    #[inline]
    pub(super) fn push(&mut self, list: &mut SlotGlyphList, glyph: Glyph) {
        let id = match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < GLYPH_CHUNK_LEN => {
                let slot = chunk.len();
                chunk.push((glyph, NO_GLYPH));
                (((self.chunks.len() - 1) << GLYPH_CHUNK_SHIFT) | slot) as u32
            }
            None => {
                let mut first = Vec::with_capacity(64);
                first.push((glyph, NO_GLYPH));
                self.chunks.push(first);
                0
            }
            Some(_) => {
                let mut chunk = Vec::with_capacity(GLYPH_CHUNK_LEN);
                chunk.push((glyph, NO_GLYPH));
                self.chunks.push(chunk);
                ((self.chunks.len() - 1) << GLYPH_CHUNK_SHIFT) as u32
            }
        };
        if list.head == NO_GLYPH {
            list.head = id;
        } else {
            let tail = list.tail;
            self.chunks[(tail >> GLYPH_CHUNK_SHIFT) as usize][(tail as usize) & GLYPH_CHUNK_MASK]
                .1 = id;
        }
        list.tail = id;
    }

    #[inline]
    pub(super) fn get(&self, id: u32) -> &(Glyph, u32) {
        &self.chunks[(id >> GLYPH_CHUNK_SHIFT) as usize][(id as usize) & GLYPH_CHUNK_MASK]
    }
}

#[derive(Default, Clone)]
pub(super) struct Slot {
    /// First cell contributed by this text object on the line.
    pub(super) text_item: usize,
    pub(super) advance: f64,
    pub(super) visual_edges: [f64; 2],
    pub(super) opening_box: Option<usize>,
    pub(super) first_glyph: Option<Glyph>,
    pub(super) extra_glyphs: SlotGlyphList,
    pub(super) font: FontId,
    pub(super) source_end: usize,
    pub(super) extent: Extent,
    pub(super) line_height: f64,
    pub(super) align: VerticalAlign,
    pub(super) attachment: Attachment,
    pub(super) measured: bool,
    pub(super) fits_line: bool,
}

impl Slot {
    #[inline]
    pub(super) fn has_glyphs(&self) -> bool {
        self.first_glyph.is_some()
    }

    #[inline]
    pub(super) fn push_glyph(&mut self, overflow: &mut SlotGlyphs, glyph: Glyph) {
        if self.first_glyph.is_none() {
            self.first_glyph = Some(glyph);
        } else {
            overflow.push(&mut self.extra_glyphs, glyph);
        }
    }

    #[inline]
    pub(super) fn clear_glyphs(&mut self) {
        self.first_glyph = None;
        self.extra_glyphs.clear();
    }
}
