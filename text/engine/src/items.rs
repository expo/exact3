#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::{cell::OnceCell, ops::Range};
use exact_layout::{Direction, LayoutUnit, NodeKey, TextStyle, UnicodeBidi, VerticalAlign};
#[derive(Clone, Debug)]
pub enum ItemKind {
    Text,
    InlineBoxStart {
        node: NodeKey,
        direction: Direction,
        continuation: bool,
        padding_start: LayoutUnit,
        border_start: LayoutUnit,
        margin_start: LayoutUnit,
        vertical_align: VerticalAlign,
        /// No padding, border or margin on any side and not positioned:
        /// the box's rectangles are those of its contents.
        paint_only: bool,
    },
    InlineBoxEnd {
        node: NodeKey,
        padding_end: LayoutUnit,
        border_end: LayoutUnit,
        margin_end: LayoutUnit,
    },
    EmptyInline {
        decorated: bool,
    },
    AtomicInline {
        node: NodeKey,
        width: LayoutUnit,
        height: LayoutUnit,
        baseline: LayoutUnit,
        vertical_align: VerticalAlign,
        /// The place of an out-of-flow box: it has no fragment on the line,
        /// so white space before it at a line's end is still the line's
        /// trailing white space (CSS Text 3 §4.1.3).
        out_of_flow: bool,
    },
    ForcedBreak,
    Tab,
    SoftHyphen,
    BidiControl(char),
}
impl PartialEq for ItemKind {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        if core::mem::discriminant(self) != core::mem::discriminant(other) {
            return false;
        }
        match (self, other) {
            (Self::Text, Self::Text)
            | (Self::ForcedBreak, Self::ForcedBreak)
            | (Self::Tab, Self::Tab)
            | (Self::SoftHyphen, Self::SoftHyphen) => true,
            (Self::BidiControl(a), Self::BidiControl(b)) => a == b,
            (Self::EmptyInline { decorated: a }, Self::EmptyInline { decorated: b }) => a == b,
            (
                Self::InlineBoxStart {
                    node: n1,
                    direction: d1,
                    continuation: c1,
                    padding_start: p1,
                    border_start: b1,
                    margin_start: m1,
                    vertical_align: v1,
                    paint_only: po1,
                },
                Self::InlineBoxStart {
                    node: n2,
                    direction: d2,
                    continuation: c2,
                    padding_start: p2,
                    border_start: b2,
                    margin_start: m2,
                    vertical_align: v2,
                    paint_only: po2,
                },
            ) => {
                n1 == n2
                    && d1 == d2
                    && c1 == c2
                    && p1 == p2
                    && b1 == b2
                    && m1 == m2
                    && v1 == v2
                    && po1 == po2
            }
            (
                Self::InlineBoxEnd {
                    node: n1,
                    padding_end: p1,
                    border_end: b1,
                    margin_end: m1,
                },
                Self::InlineBoxEnd {
                    node: n2,
                    padding_end: p2,
                    border_end: b2,
                    margin_end: m2,
                },
            ) => n1 == n2 && p1 == p2 && b1 == b2 && m1 == m2,
            (
                Self::AtomicInline {
                    node: n1,
                    width: w1,
                    height: h1,
                    baseline: b1,
                    vertical_align: v1,
                    out_of_flow: o1,
                },
                Self::AtomicInline {
                    node: n2,
                    width: w2,
                    height: h2,
                    baseline: b2,
                    vertical_align: v2,
                    out_of_flow: o2,
                },
            ) => n1 == n2 && w1 == w2 && h1 == h2 && b1 == b2 && v1 == v2 && o1 == o2,
            _ => false,
        }
    }
}
/// The parts of the place rule (LLP 1186). A development paragraph can leave
/// one out, so that a captured control family shows which of its controls
/// each decides (LLP 1177.010 W1); a release build cannot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceRule {
    /// A box whose entire text collapses keeps an empty inline position.
    CollapsedBox,
    /// A preserved newline supplies its source range at the line edge.
    NewlineRange,
    /// A forced ending outside a kept space’s bidi item follows its soft wrap.
    WrapBeforeNewline,
    /// A preserved tab spans the distance to its stop in text selection.
    TabRange,
    /// A directional mark occupies its source position in the visual line.
    DirectionalMark,
    /// A discretionary hyphen has a source position and a separate painted glyph.
    DiscretionaryPiece,
    /// A word ending in a discretionary hyphen must fit before its following space.
    HyphenBeforeSpace,
    /// Break-spaces fits bidi text items and publishes a space at its visual level.
    BreakSpacesLevel,
    /// A paragraph’s first preserved spaces are a separate text item.
    LeadingSpaceRun,
    /// A fitting soft continuation of a hanging text item splits at its first space.
    SpaceAfterPlace,
    /// A break between preserved spaces also falls after the intervening places.
    PlaceBetweenSpaces,
    /// A soft break projected through separated places retains the leading opportunity.
    SeparatedPlaces,
    /// An overflowing word keeps the place within a continuous run of hanging space.
    OverflowingWord,
    /// White-space collapsing reads past a place.
    Collapsing,
    /// A line's leading collapsible spaces are removed past a place.
    LeadingTrim,
    /// White space before a place that ends a line trails by its own
    /// `white-space`, not the place's.
    TrailingTrim,
    /// White space a reordered line keeps before its last places is reset.
    Reset,
    /// A wrap the text allows where a place stands may fall on either side
    /// of it.
    Wrap,
    /// A soft hyphen taken before a place draws its hyphen.
    SoftHyphen,
    /// A paragraph's last break stays its end where an empty inline box
    /// and a place end the paragraph.
    EndStays,
    /// A character the reordering removed is painted beside the cell after
    /// it on its line, at that cell's level.
    RemovedBesideNext,
}
impl ItemKind {
    /// A source-bearing instance has its own selection interval outside glyph clusters.
    pub fn glyphless_interval(&self) -> bool {
        matches!(
            self,
            Self::Tab | Self::ForcedBreak | Self::BidiControl('\u{200e}' | '\u{200f}' | '\u{61c}')
        )
    }

    /// The place of an out-of-flow box. It is no content of its line (LLP
    /// 1186): white-space collapsing, the trimming of a line's leading and
    /// trailing white space, the reset of trailing white space when a line
    /// is reordered and the hyphen of a taken soft hyphen all read the
    /// paragraph as if the place were not there, whatever its own style.
    pub(crate) fn place(&self) -> bool {
        matches!(
            self,
            ItemKind::AtomicInline {
                out_of_flow: true,
                ..
            }
        )
    }
    /// An empty inline box and an out-of-flow box's place occupy no
    /// character in line breaking: neither introduces a soft wrap
    /// opportunity (CSS Text 3 §5.1).
    pub(crate) fn outside_line_breaking(&self) -> bool {
        matches!(self, ItemKind::EmptyInline { .. }) || self.place()
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    pub bytes: Range<usize>,
    pub source: Range<usize>,
    pub style: usize,
}
const ITEM_CHUNK: usize = 1024;

#[derive(Clone, Debug, Default)]
struct ItemChunks {
    chunks: Vec<Vec<Item>>,
}
impl ItemChunks {
    fn push(&mut self, item: Item) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < ITEM_CHUNK => chunk.push(item),
            None => {
                let mut first = Vec::with_capacity(8);
                first.push(item);
                self.chunks.push(first);
            }
            Some(_) => {
                let mut chunk = Vec::with_capacity(ITEM_CHUNK);
                chunk.push(item);
                self.chunks.push(chunk);
            }
        }
    }
    fn last(&self) -> Option<&Item> {
        self.chunks.last().and_then(|c| c.last())
    }
    fn iter(&self) -> impl Iterator<Item = &Item> {
        self.chunks.iter().flat_map(|c| c.iter())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Items {
    text: String,
    items: ItemChunks,
    utf16: OnceCell<Vec<(usize, usize)>>,
    /// The open inline boxes and whether each, or a box around it, has an
    /// edge: an empty box's paint position is derived here, so every path
    /// that builds items (the collector, an edit's window) makes the same.
    open: Vec<(NodeKey, bool)>,
}
impl Items {
    pub fn plain(text: &str) -> Self {
        let mut items = Self::default();
        items.reserve_text(text.len());
        items.push_text(text, 0, 0);
        items
    }
    pub fn reserve_text(&mut self, additional: usize) {
        self.text.reserve(additional);
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter()
    }
    pub fn utf16_offset(&self, byte: usize) -> Option<usize> {
        let map = self.utf16.get_or_init(|| {
            let mut utf16 = 0;
            let mut map: Vec<_> = self
                .text
                .char_indices()
                .map(|(i, ch)| {
                    let entry = (i, utf16);
                    utf16 += ch.len_utf16();
                    entry
                })
                .collect();
            map.push((self.text.len(), utf16));
            map
        });
        map.binary_search_by_key(&byte, |p| p.0)
            .ok()
            .map(|i| map[i].1)
    }
    pub fn push_text(&mut self, s: &str, source: usize, style: usize) {
        let mut run = 0;
        for (i, ch) in s.char_indices() {
            let kind = match ch {
                '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                    ItemKind::ForcedBreak
                }
                '\t' => ItemKind::Tab,
                '\u{ad}' => ItemKind::SoftHyphen,
                '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{61c}' => ItemKind::BidiControl(ch),
                _ => continue,
            };
            if i > run {
                self.append(ItemKind::Text, &s[run..i], source + run..source + i, style)
            }
            run = i + ch.len_utf8();
            self.append(kind, &s[i..run], source + i..source + run, style);
        }
        if run < s.len() {
            self.append(
                ItemKind::Text,
                &s[run..],
                source + run..source + s.len(),
                style,
            )
        }
    }
    pub fn push(&mut self, kind: ItemKind, source: Range<usize>, style: usize) {
        match kind {
            ItemKind::InlineBoxStart {
                node, paint_only, ..
            } => {
                let outer = self.open.last().is_some_and(|o| o.1);
                self.open.push((node, outer || !paint_only));
            }
            ItemKind::InlineBoxEnd { node, .. } => {
                let decorated = self
                    .open
                    .iter()
                    .rposition(|o| o.0 == node)
                    .map(|i| self.open.drain(i..).next().unwrap().1);
                let empty = matches!(
                    self.items.last(),
                    Some(Item { kind: ItemKind::InlineBoxStart { node: start, .. }, .. }) if *start == node
                );
                if let (true, Some(decorated)) = (empty, decorated) {
                    self.push(
                        ItemKind::EmptyInline { decorated },
                        source.start..source.start,
                        style,
                    );
                }
            }
            _ => (),
        }
        let mut buf = [0; 4];
        let s = match kind {
            ItemKind::AtomicInline { .. } => "\u{fffc}",
            // A paint position that is no character of the paragraph: a
            // word joiner is removed by the bidi algorithm (UAX #9 X9), is
            // not white space and has no script; line breaking projects it
            // out.
            ItemKind::EmptyInline { .. } => "\u{2060}",
            ItemKind::ForcedBreak => "\u{2028}",
            ItemKind::Tab => "\t",
            ItemKind::SoftHyphen => "\u{ad}",
            ItemKind::BidiControl(c) => c.encode_utf8(&mut buf),
            ItemKind::InlineBoxStart { .. } | ItemKind::InlineBoxEnd { .. } => "",
            ItemKind::Text => panic!("use push_text for text"),
        };
        self.append(kind, s, source, style)
    }
    /// Appends the controls surrounding a styled inline. Each virtual scalar maps
    /// to the insertion point at its opening or closing source edge.
    pub fn push_bidi_edge(
        &mut self,
        mode: UnicodeBidi,
        direction: Direction,
        opening: bool,
        source: usize,
        style: usize,
    ) {
        let (open, close) = crate::bidi::controls(mode, direction);
        for ch in (if opening { open } else { close }).chars() {
            self.push(ItemKind::BidiControl(ch), source..source, style)
        }
    }
    fn append(&mut self, kind: ItemKind, s: &str, source: Range<usize>, style: usize) {
        self.utf16.take();
        let start = self.text.len();
        self.text.push_str(s);
        self.items.push(Item {
            kind,
            bytes: start..self.text.len(),
            source,
            style,
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub byte: usize,
    pub source: Range<usize>,
    pub ch: char,
    pub style: usize,
    pub kind: ItemKind,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub text: exact_layout::ShapeParagraph,
    pub cells: Vec<Cell>,
    pub edges: Vec<Item>,
    pub(crate) has_paint_positions: bool,
    pub(crate) space_or_hyphen_shapes: Vec<usize>,
    /// An out-of-flow box has its place in the paragraph.
    pub(crate) has_place: bool,
    indices: Vec<u32>,
}
impl Flow {
    pub(crate) fn with_capacity(bytes: usize, cells: usize) -> Self {
        Self {
            text: exact_layout::ShapeParagraph::with_capacity(bytes),
            indices: Vec::with_capacity(bytes),
            cells: Vec::with_capacity(cells),
            ..Self::default()
        }
    }

    pub(crate) fn push_cell(&mut self, mut c: Cell) {
        self.has_paint_positions |= c.kind.outside_line_breaking();
        self.has_place |= c.kind.place();
        c.byte = self.text.len();
        let i = u32::try_from(self.cells.len()).expect("paragraph exceeds cluster index range");
        self.indices.push(i);
        let extra = c.ch.len_utf8() - 1;
        if extra != 0 {
            for _ in 0..extra {
                self.indices.push(i + 1);
            }
        }
        self.text.push(c.ch);
        if matches!(c.kind, ItemKind::Tab | ItemKind::SoftHyphen) {
            self.space_or_hyphen_shapes.push(self.cells.len());
        }
        self.cells.push(c);
    }
    pub(crate) fn edges_at(&self, byte: usize) -> impl Iterator<Item = &Item> {
        let start = self.edges.partition_point(|edge| edge.bytes.start < byte);
        self.edges[start..]
            .iter()
            .take_while(move |edge| edge.bytes.start == byte)
    }
    /// One flag per opening inline, from outermost to innermost.
    pub(crate) fn opening_decorations_at(&self, byte: usize) -> impl Iterator<Item = bool> + '_ {
        self.edges_at(byte).filter_map(|edge| match edge.kind {
            ItemKind::InlineBoxStart { paint_only, .. } => Some(!paint_only),
            _ => None,
        })
    }
    pub(crate) fn opens_inline_at(&self, byte: usize) -> bool {
        self.opening_decorations_at(byte).next().is_some()
    }
    pub(crate) fn resumes_outer_text_at(&self, byte: usize) -> bool {
        self.edges_at(byte).next().is_some() && !self.opens_inline_at(byte)
    }
    /// Whether a source text item continues between these two characters.
    /// Even equal computed styles can belong to distinct text fragments.
    pub(crate) fn same_text_item(&self, left: usize, right: usize) -> bool {
        if self.cells[left].style != self.cells[right].style {
            return false;
        }
        let edge = self
            .edges
            .partition_point(|edge| edge.bytes.start <= self.byte(left));
        self.edges
            .get(edge)
            .is_none_or(|edge| edge.bytes.start > self.byte(right))
    }

    pub fn styles_valid(&self, styles: &[TextStyle]) -> bool {
        self.cells.iter().all(|c| c.style < styles.len())
    }
    pub fn index(&self, byte: usize) -> usize {
        self.indices
            .get(byte)
            .map_or(self.cells.len(), |&i| i as usize)
    }
    pub fn byte(&self, i: usize) -> usize {
        self.cells.get(i).map_or(self.text.len(), |c| c.byte)
    }
}
