//! Rectangle projections indexed by their half-open block interval.
use super::geometry::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

const SMALL_LIMIT: usize = 16;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Edges {
    left: U,
    right: U,
}
impl Edges {
    const FREE: Self = Self {
        left: U::MIN,
        right: U::MAX,
    };
    #[inline]
    fn intersect(self, b: Self) -> Self {
        Self {
            left: self.left.max(b.left),
            right: self.right.min(b.right),
        }
    }
}

#[derive(Clone, Copy)]
struct Band {
    cover: Edges,
    subtree: Edges,
    children: [u32; 2],
}
impl Default for Band {
    fn default() -> Self {
        Self {
            cover: Edges::FREE,
            subtree: Edges::FREE,
            children: [NONE, NONE],
        }
    }
}

#[derive(Default)]
struct BandTree {
    nodes: Vec<Band>,
}
impl BandTree {
    fn insert(&mut self, top: i64, bottom: i64, edges: Edges) {
        if self.nodes.is_empty() {
            self.nodes.push(Band::default());
        }
        self.insert_at(0, START, END, top, bottom, edges);
    }
    fn insert_at(&mut self, idx: usize, start: i64, end: i64, top: i64, bottom: i64, edges: Edges) {
        self.nodes[idx].subtree = self.nodes[idx].subtree.intersect(edges);
        if top <= start && end <= bottom {
            self.nodes[idx].cover = self.nodes[idx].cover.intersect(edges);
            return;
        }
        let mid = (start + end).div_euclid(2);
        if top < mid {
            let mut left = self.nodes[idx].children[0];
            if left == NONE {
                left = self.nodes.len() as u32;
                self.nodes.push(Band::default());
                self.nodes[idx].children[0] = left;
            }
            self.insert_at(left as usize, start, mid, top, bottom, edges);
        }
        if mid < bottom {
            let mut right = self.nodes[idx].children[1];
            if right == NONE {
                right = self.nodes.len() as u32;
                self.nodes.push(Band::default());
                self.nodes[idx].children[1] = right;
            }
            self.insert_at(right as usize, mid, end, top, bottom, edges);
        }
    }
    fn query(&self, top: i64, bottom: i64) -> Edges {
        if self.nodes.is_empty() {
            return Edges::FREE;
        }
        self.query_at(0, START, END, top, bottom)
    }
    fn query_at(&self, idx: usize, start: i64, end: i64, top: i64, bottom: i64) -> Edges {
        let node = self.nodes[idx];
        if top <= start && end <= bottom {
            return node.subtree;
        }
        let mid = (start + end).div_euclid(2);
        let mut edges = node.cover;
        if top < mid && node.children[0] != NONE {
            edges =
                edges.intersect(self.query_at(node.children[0] as usize, start, mid, top, bottom));
        }
        if mid < bottom && node.children[1] != NONE {
            edges =
                edges.intersect(self.query_at(node.children[1] as usize, mid, end, top, bottom));
        }
        edges
    }
}

#[derive(Default)]
pub(super) struct Bands {
    /// Small inline buffer avoiding segment-tree allocation for <= SMALL_LIMIT exclusions.
    small: Vec<ExclusionRect>,
    tree: BandTree,
    bottoms: alloc::collections::BTreeSet<U>,
    using_tree: bool,
}
const START: i64 = i32::MIN as i64;
const END: i64 = i32::MAX as i64 + 1;

#[inline]
fn rect_interval(e: ExclusionRect) -> Option<(i64, i64, Edges)> {
    let r = e.rect;
    let lo = i64::from(r.y.raw());
    let hi = i64::from((r.y + r.height).raw());
    if lo >= hi || r.width <= Z {
        return None;
    }
    let edge = if e.side == FloatSide::Left {
        Edges {
            left: r.x + r.width,
            ..Edges::FREE
        }
    } else {
        Edges {
            right: r.x,
            ..Edges::FREE
        }
    };
    Some((lo, hi, edge))
}

impl Bands {
    pub fn add(&mut self, e: ExclusionRect) {
        let Some((lo, hi, edge)) = rect_interval(e) else {
            return;
        };
        if !self.using_tree {
            if self.small.len() < SMALL_LIMIT {
                self.small.push(e);
                return;
            }
            self.using_tree = true;
            for prev in core::mem::take(&mut self.small) {
                if let Some((plo, phi, pedge)) = rect_interval(prev) {
                    self.bottoms.insert(prev.rect.y + prev.rect.height);
                    self.tree.insert(plo, phi, pedge);
                }
            }
        }
        self.bottoms.insert(e.rect.y + e.rect.height);
        self.tree.insert(lo, hi, edge);
    }
    pub fn next_bottom(&self, y: U) -> Option<U> {
        if !self.using_tree {
            let mut best: Option<U> = None;
            for e in &self.small {
                let b = e.rect.y + e.rect.height;
                if b > y {
                    best = Some(best.map_or(b, |cur| cur.min(b)));
                }
            }
            return best;
        }
        use core::ops::Bound::{Excluded, Unbounded};
        self.bottoms.range((Excluded(y), Unbounded)).next().copied()
    }
    /// The innermost left and right float edges over the half-open block
    /// interval, in the coordinates the rectangles were added in, or `None`
    /// where no float covers it. One query reads at most two nodes a level.
    pub fn edges(&self, top: U, bottom: U) -> [Option<U>; 2] {
        let (lo, hi) = (i64::from(top.raw()), i64::from(bottom.raw()));
        if lo >= hi {
            return [None; 2];
        }
        let e = self.query_edges(lo, hi);
        [
            (e.left != U::MIN).then_some(e.left),
            (e.right != U::MAX).then_some(e.right),
        ]
    }
    #[inline]
    fn query_edges(&self, lo: i64, hi: i64) -> Edges {
        if !self.using_tree {
            let mut edges = Edges::FREE;
            for &e in &self.small {
                let r = e.rect;
                let rlo = i64::from(r.y.raw());
                let rhi = i64::from((r.y + r.height).raw());
                if rlo < hi && lo < rhi {
                    if e.side == FloatSide::Left {
                        edges.left = edges.left.max(r.x + r.width);
                    } else {
                        edges.right = edges.right.min(r.x);
                    }
                }
            }
            return edges;
        }
        self.tree.query(lo, hi)
    }
    pub fn free(
        &self,
        origin: LayoutPoint,
        top: U,
        bottom: U,
        width: U,
        direction: Direction,
    ) -> Vec<(U, U)> {
        let lo = i64::from((origin.y + top).raw());
        let hi = i64::from((origin.y + bottom).raw());
        if lo >= hi {
            return vec![(Z, width)];
        }
        let e = self.query_edges(lo, hi);
        let left = (e.left - origin.x).max(Z);
        let right = (e.right - origin.x).min(width);
        if width == Z {
            let start = match direction {
                Direction::Ltr => left,
                Direction::Rtl => right,
            };
            vec![(start, start)]
        } else {
            vec![(left, right)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_free(rects: &[ExclusionRect], width: U, top: U, bottom: U) -> Vec<(U, U)> {
        let mut left = Z;
        let mut right = width;
        for e in rects {
            let r = e.rect;
            if r.y < bottom && r.y + r.height > top {
                match e.side {
                    FloatSide::Left => left = left.max(r.x + r.width),
                    FloatSide::Right => right = right.min(r.x),
                    _ => {}
                }
            }
        }
        vec![(left, right)]
    }

    #[test]
    fn small_vec_and_promoted_band_arena_match_naive_scan() {
        let width = U::from_raw(600 * 64);
        let mut rects = Vec::new();
        for count in [1usize, 8, 16, 17, 32, 48] {
            while rects.len() < count {
                let i = rects.len() as i32;
                let side = if i % 2 == 0 {
                    FloatSide::Left
                } else {
                    FloatSide::Right
                };
                let y = U::from_raw((i * 15) * 64);
                let height = U::from_raw(40 * 64);
                let span = U::from_raw(((i % 5) * 35 + 40) * 64);
                let x = if side == FloatSide::Left {
                    Z
                } else {
                    width - span
                };
                rects.push(ExclusionRect {
                    side,
                    rect: LayoutRect {
                        x,
                        y,
                        width: span,
                        height,
                    },
                });
            }
            let mut bands = Bands::default();
            for &r in &rects {
                bands.add(r);
            }
            assert_eq!(bands.using_tree, count > SMALL_LIMIT);
            for y in (0..count as i32 * 15 + 60).step_by(7) {
                let top = U::from_raw(y * 64);
                let bottom = U::from_raw((y + 20) * 64);
                assert_eq!(
                    bands.free(LayoutPoint::default(), top, bottom, width, Direction::Ltr),
                    naive_free(&rects, width, top, bottom),
                    "count={count} y={y}"
                );
                let expected_next = rects
                    .iter()
                    .map(|e| e.rect.y + e.rect.height)
                    .filter(|&b| b > top)
                    .min();
                assert_eq!(
                    bands.next_bottom(top),
                    expected_next,
                    "next count={count} y={y}"
                );
            }
        }
    }
}
