//! Operators that read the destination (LLP 1187 D4.5): the draw's pixels
//! are copied from the canvas into a scratch texture, tile by tile, and the
//! shader reads the copy. A tile is a square of the canvas aligned to its
//! side, at most [`SCRATCH`] pixels, and lands in the scratch at its
//! coordinates modulo [`SCRATCH`].
use crate::{
    CompositeOp, Ink, RowSpan,
    gpu::{Batch, fits},
    resources::BLENDS,
    shaders::STRIDE,
};
use exact_gpu_device::Rect;
use std::collections::VecDeque;

/// The scratch texture's side: 256 x 256 BGRA8, 256 KiB, charged within the
/// painter's reserve.
pub const SCRATCH: u32 = 256;
/// The tile of an unbounded operator under a fractional clip, whose copy,
/// erase and addition stay in one submission.
pub(crate) const SMALL_TILE: u32 = 64;

/// The destination-reading operators in `CompositeOp` order from
/// `Multiply`, each its fragment entry; then the four unbounded operators'
/// additions under a fractional clip.
pub(crate) const ENTRIES: [&str; 18] = [
    "fs_multiply",
    "fs_overlay",
    "fs_darken",
    "fs_lighten",
    "fs_color_dodge",
    "fs_color_burn",
    "fs_hard_light",
    "fs_soft_light",
    "fs_difference",
    "fs_exclusion",
    "fs_hue",
    "fs_saturation",
    "fs_color",
    "fs_luminosity",
    "fs_source_in",
    "fs_source_out",
    "fs_destination_in",
    "fs_destination_atop",
];

impl CompositeOp {
    /// Operators whose result needs the destination's colour in the shader.
    pub fn reads_destination(self) -> bool {
        self as u32 >= Self::Multiply as u32
    }
    /// The entry of a destination-reading operator, or of an unbounded one's
    /// addition under a fractional clip.
    pub(crate) fn entry(self) -> Option<usize> {
        match self as u32 {
            m if m >= Self::Multiply as u32 => Some((m - Self::Multiply as u32) as usize),
            u if self.unbounded() && self != Self::Copy => {
                Some(14 + (u - Self::SourceIn as u32) as usize)
            }
            _ => None,
        }
    }
}

/// The spans of one shape cut at the edges of `tile`-pixel squares, grouped
/// by square in row order, each with the box its spans cover.
pub(crate) fn tiles(spans: Vec<RowSpan>, tile: u32) -> Vec<((u32, u32), (Rect, Vec<RowSpan>))> {
    let mut pieces = Vec::<((u32, u32), RowSpan)>::new();
    for s in spans {
        let mut x = s.x;
        while x < s.end() {
            let cut = ((x / tile + 1) * tile).min(s.end());
            let bytes = match s.bytes.is_empty() {
                true => vec![],
                false => s.bytes[(x - s.x) as usize..(cut - s.x) as usize].to_vec(),
            };
            let piece = RowSpan {
                x,
                y: s.y,
                width: cut - x,
                bytes,
            };
            pieces.push(((s.y / tile, x / tile), piece));
            x = cut;
        }
    }
    // Stable sort preserves span order within each tile square while matching BTreeMap key order.
    pieces.sort_by_key(|(key, _)| *key);
    let mut out = Vec::<((u32, u32), (Rect, Vec<RowSpan>))>::new();
    for (key, piece) in pieces {
        match out.last_mut() {
            Some((last_key, (r, group))) if *last_key == key => {
                r.include(&piece);
                group.push(piece);
            }
            _ => {
                let mut r = Rect::default_at(piece.x, piece.y);
                r.include(&piece);
                out.push((key, (r, vec![piece])));
            }
        }
    }
    out
}

trait Bounds {
    fn default_at(x: u32, y: u32) -> Self;
    fn include(&mut self, s: &RowSpan);
}
impl Bounds for Rect {
    fn default_at(x: u32, y: u32) -> Self {
        Rect {
            x,
            y,
            width: 0,
            height: 0,
        }
    }
    fn include(&mut self, s: &RowSpan) {
        let (x0, y0) = (self.x.min(s.x), self.y.min(s.y));
        let x1 = (self.x + self.width).max(s.end());
        let y1 = (self.y + self.height).max(s.y + 1);
        *self = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
    }
}

/// The most a list's destination reads may cost (LLP 1187 D4.5): copies
/// into the scratch, the pass breaks they cause (one a group of copies made
/// together) and the pixels they copy, four bytes each. A list past any is
/// refused by name before any of it is submitted.
pub const COPY_BUDGET: Budget = Budget {
    copies: 4096,
    breaks: 256,
    pixels: 1 << 22,
};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub copies: u32,
    pub breaks: u32,
    pub pixels: u64,
}
/// A list's destination reads as they are planned: what they cost so far
/// and the group of copies a following draw may join.
#[derive(Default)]
pub(crate) struct Copies {
    pub spent: Budget,
    /// The open group: its first batch's index, the canvas boxes it copies
    /// and the instance and atlas bytes its batches need in one submission.
    open: Option<(usize, Vec<Rect>, (u32, u32))>,
}
fn disjoint(a: &Rect, b: &Rect) -> bool {
    a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y
}
/// Where a box within one tile lands in the scratch.
fn placed(r: &Rect) -> Rect {
    Rect {
        x: r.x % SCRATCH,
        y: r.y % SCRATCH,
        ..r.clone()
    }
}
impl Copies {
    /// Ends the open group: what follows may read pixels drawn since.
    pub fn close(&mut self) {
        self.open = None;
    }
    fn charge(&mut self, region: &Rect, starts: bool) {
        self.spent.copies += 1;
        self.spent.breaks += u32::from(starts);
        self.spent.pixels += u64::from(region.width) * u64::from(region.height);
    }
    /// Adds `batch`, which reads `region` of the canvas, to the open group if
    /// its box and its place in the scratch are clear of the group's and the
    /// group still fits one submission; else it starts a group. A group's
    /// copies are made together before its first batch draws, so no batch of
    /// it reads a pixel another drew.
    fn join(
        &mut self,
        out: &mut VecDeque<Batch>,
        region: Rect,
        cost: (u32, u32),
        mut batch: Batch,
    ) {
        if let Some((first, boxes, total)) = &mut self.open
            && boxes
                .iter()
                .all(|b| disjoint(b, &region) && disjoint(&placed(b), &placed(&region)))
            && fits(total.0 + cost.0, total.1 + cost.1)
        {
            *total = (total.0 + cost.0, total.1 + cost.1);
            boxes.push(region.clone());
            let head = &mut out[*first];
            head.copies.push(region.clone());
            head.group = Some(*total);
            self.charge(&region, false);
            out.push_back(batch);
            return;
        }
        self.charge(&region, true);
        self.open = Some((out.len(), vec![region.clone()], cost));
        batch.copies = vec![region];
        batch.group = Some(cost);
        out.push_back(batch);
    }
    fn check(&self) -> Result<(), String> {
        let (s, b) = (self.spent, COPY_BUDGET);
        match s.copies <= b.copies && s.breaks <= b.breaks && s.pixels <= b.pixels {
            true => Ok(()),
            false => Err(format!(
                "a list's destination reads exceed the painter's budget of {} copies, {} pass \
                 breaks and {} copied pixels; fix: draw fewer or smaller operators that read the \
                 destination",
                b.copies, b.breaks, b.pixels
            )),
        }
    }
}
/// The instance and atlas bytes `spans` need in one submission.
fn cost(spans: &[RowSpan], shaded: bool) -> (u32, u32) {
    let instances: u32 = match shaded {
        true => spans.iter().map(|s| s.width).sum(),
        false => spans.len() as u32,
    };
    let atlas: u32 = spans.iter().map(|s| s.bytes.len() as u32).sum();
    (instances * STRIDE, atlas)
}
/// A tile's spans cut into runs of rows that each fit one submission, each
/// with the box it covers and its cost.
fn chunks(spans: Vec<RowSpan>, shaded: bool) -> Vec<(Rect, Vec<RowSpan>, (u32, u32))> {
    let mut out: Vec<(Rect, Vec<RowSpan>, (u32, u32))> = vec![];
    for s in spans {
        let c = cost(std::slice::from_ref(&s), shaded);
        match out.last_mut() {
            Some((r, group, total)) if fits(total.0 + c.0, total.1 + c.1) => {
                r.include(&s);
                *total = (total.0 + c.0, total.1 + c.1);
                group.push(s);
            }
            _ => {
                let mut r = Rect::default_at(s.x, s.y);
                r.include(&s);
                out.push((r, vec![s], c));
            }
        }
    }
    out
}

/// A destination-reading draw's batches over `shape`, its spans clipped: for
/// an operator from `Multiply`, one a run of a tile's rows that fits one
/// submission, each copying the box its spans cover, joined to the open
/// group where it can be; for an unbounded operator under a fractional clip,
/// a tile at a time, the copy, the clip's erase over the tile and the shape's
/// addition, which one submission holds together (refused by name past it).
/// Every copy is charged to `plan`, and a list past [`COPY_BUDGET`] refused.
pub(crate) fn batches(
    op: CompositeOp,
    shape: Vec<RowSpan>,
    extent: Option<Vec<RowSpan>>,
    ink: Ink,
    scissor: Rect,
    plan: &mut Copies,
    out: &mut VecDeque<Batch>,
) -> Result<(), String> {
    let entry = op.entry().expect("a destination-reading operator");
    let pipeline = BLENDS.len() as u32 + entry as u32;
    let batch = |spans: Vec<RowSpan>, ink: Ink, pipeline| Batch {
        spans: spans.into_iter(),
        leading: 0,
        ink,
        pipeline,
        scissor: scissor.clone(),
        constant: None,
        copies: vec![],
        group: None,
        glyphs: None,
        blur_tiles: None,
    };
    let shaded = matches!(ink, Ink::Shaded(_));
    let Some(extent) = extent else {
        for (_, (_, spans)) in tiles(shape, SCRATCH) {
            for (region, spans, c) in chunks(spans, shaded) {
                plan.join(out, region, c, batch(spans, ink.clone(), pipeline));
            }
        }
        return plan.check();
    };
    plan.close();
    let mut shape = tiles(shape, SMALL_TILE).into_iter().peekable();
    for (key, (_, erase)) in tiles(extent, SMALL_TILE) {
        while shape.peek().is_some_and(|(k, _)| *k < key) {
            shape.next();
        }
        let added = match shape.peek() {
            Some((k, _)) if *k == key => shape.next().map(|(_, v)| v),
            _ => None,
        };
        let mut first = batch(
            erase,
            Ink::Solid([1.; 4]),
            CompositeOp::DestinationOut as u32,
        );
        if let Some((region, spans)) = added {
            let (a, b) = (cost(first.spans.as_slice(), false), cost(&spans, shaded));
            let (instances, atlas) = (a.0 + b.0, a.1 + b.1);
            if !fits(instances, atlas) {
                return Err(format!(
                    "{op:?} under a fractional clip with a {SMALL_TILE}-pixel tile past one \
                     submission; simplify the clip or the shape"
                ));
            }
            plan.charge(&region, true);
            first.copies = vec![region];
            first.group = Some((instances, atlas));
            out.push_back(first);
            out.push_back(batch(spans, ink.clone(), pipeline));
        } else {
            out.push_back(first);
        }
    }
    plan.close();
    plan.check()
}
