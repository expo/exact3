//! Rectangle projections indexed by their half-open block interval.
use super::geometry::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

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
    fn intersect(self, b: Self) -> Self {
        Self {
            left: self.left.max(b.left),
            right: self.right.min(b.right),
        }
    }
}
struct Band {
    cover: Edges,
    subtree: Edges,
    children: [Option<Box<Band>>; 2],
}
impl Default for Band {
    fn default() -> Self {
        Self {
            cover: Edges::FREE,
            subtree: Edges::FREE,
            children: [None, None],
        }
    }
}
impl Band {
    fn insert(&mut self, start: i64, end: i64, top: i64, bottom: i64, edges: Edges) {
        self.subtree = self.subtree.intersect(edges);
        if top <= start && end <= bottom {
            self.cover = self.cover.intersect(edges);
            return;
        }
        let mid = (start + end).div_euclid(2);
        if top < mid {
            self.children[0]
                .get_or_insert_with(Default::default)
                .insert(start, mid, top, bottom, edges)
        }
        if mid < bottom {
            self.children[1]
                .get_or_insert_with(Default::default)
                .insert(mid, end, top, bottom, edges)
        }
    }
    fn query(&self, start: i64, end: i64, top: i64, bottom: i64) -> Edges {
        if top <= start && end <= bottom {
            return self.subtree;
        }
        let mid = (start + end).div_euclid(2);
        let mut edges = self.cover;
        if top < mid {
            if let Some(c) = &self.children[0] {
                edges = edges.intersect(c.query(start, mid, top, bottom))
            }
        }
        if mid < bottom {
            if let Some(c) = &self.children[1] {
                edges = edges.intersect(c.query(mid, end, top, bottom))
            }
        }
        edges
    }
}
#[derive(Default)]
pub(super) struct Bands(Band, alloc::collections::BTreeSet<U>);
const START: i64 = i32::MIN as i64;
const END: i64 = i32::MAX as i64 + 1;
impl Bands {
    pub fn add(&mut self, e: ExclusionRect) {
        let r = e.rect;
        let lo = i64::from(r.y.raw());
        let hi = i64::from((r.y + r.height).raw());
        if lo >= hi || r.width <= Z {
            return;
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
        self.1.insert(r.y + r.height);
        self.0.insert(START, END, lo, hi, edge)
    }
    pub fn next_bottom(&self, y: U) -> Option<U> {
        use core::ops::Bound::{Excluded, Unbounded};
        self.1.range((Excluded(y), Unbounded)).next().copied()
    }
    /// The innermost left and right float edges over the half-open block
    /// interval, in the coordinates the rectangles were added in, or `None`
    /// where no float covers it. One query reads at most two nodes a level.
    pub fn edges(&self, top: U, bottom: U) -> [Option<U>; 2] {
        let (lo, hi) = (i64::from(top.raw()), i64::from(bottom.raw()));
        if lo >= hi {
            return [None; 2];
        }
        let e = self.0.query(START, END, lo, hi);
        [
            (e.left != U::MIN).then_some(e.left),
            (e.right != U::MAX).then_some(e.right),
        ]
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
        let e = self.0.query(START, END, lo, hi);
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
