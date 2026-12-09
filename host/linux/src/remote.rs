//! A D-pad's focus search (LLP 1115.001.003 D3, D4). A device with no pointer moves the
//! focus with its arrows, by the rules of Android's `FocusFinder`
//! (`frameworks/base/core/java/android/view/FocusFinder.java`).

use crate::frame::Rect;

/// The way an arrow moves the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn across(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// A box's left, top, right and bottom.
type Edges = (f32, f32, f32, f32);

fn edges(r: Rect) -> Edges {
    (
        r.x as f32,
        r.y as f32,
        (r.x + r.w) as f32,
        (r.y + r.h) as f32,
    )
}

/// `t` lies in `d` from `s` (`isCandidate`).
fn candidate(d: Direction, s: Edges, t: Edges) -> bool {
    match d {
        Direction::Left => (s.2 > t.2 || s.0 >= t.2) && s.0 > t.0,
        Direction::Right => (s.0 < t.0 || s.2 <= t.0) && s.2 < t.2,
        Direction::Up => (s.3 > t.3 || s.1 >= t.3) && s.1 > t.1,
        Direction::Down => (s.1 < t.1 || s.3 <= t.1) && s.3 < t.3,
    }
}

/// `t` overlaps `s`'s beam: its extent across `d` (`beamsOverlap`).
fn in_beam(d: Direction, s: Edges, t: Edges) -> bool {
    match d.across() {
        true => t.3 > s.1 && t.1 < s.3,
        false => t.2 > s.0 && t.0 < s.2,
    }
}

/// `t` lies wholly beyond `s`'s edge in `d` (`isToDirectionOf`).
fn beyond(d: Direction, s: Edges, t: Edges) -> bool {
    match d {
        Direction::Left => s.0 >= t.2,
        Direction::Right => s.2 <= t.0,
        Direction::Up => s.1 >= t.3,
        Direction::Down => s.3 <= t.1,
    }
}

/// The gap from `s`'s edge to `t`'s near edge along `d` (`majorAxisDistance`).
fn major(d: Direction, s: Edges, t: Edges) -> f32 {
    let gap = match d {
        Direction::Left => s.0 - t.2,
        Direction::Right => t.0 - s.2,
        Direction::Up => s.1 - t.3,
        Direction::Down => t.1 - s.3,
    };
    gap.max(0.0)
}

/// The distance from `s`'s edge to `t`'s far edge along `d`
/// (`majorAxisDistanceToFarEdge`).
fn major_far(d: Direction, s: Edges, t: Edges) -> f32 {
    let gap = match d {
        Direction::Left => s.0 - t.0,
        Direction::Right => t.2 - s.2,
        Direction::Up => s.1 - t.1,
        Direction::Down => t.3 - s.3,
    };
    gap.max(1.0)
}

/// The distance between the centres across `d` (`minorAxisDistance`).
fn minor(d: Direction, s: Edges, t: Edges) -> f32 {
    match d.across() {
        true => ((s.1 + s.3) / 2.0 - (t.1 + t.3) / 2.0).abs(),
        false => ((s.0 + s.2) / 2.0 - (t.0 + t.2) / 2.0).abs(),
    }
}

/// `a`, in `s`'s beam, beats `b`, outside it (`beamBeats`): always across,
/// and up or down unless `b` is nearer than `a`'s near edge.
fn beam_beats(d: Direction, s: Edges, a: Edges, b: Edges) -> bool {
    if in_beam(d, s, b) || !in_beam(d, s, a) {
        return false;
    }
    !beyond(d, s, b) || d.across() || major(d, s, a) < major_far(d, s, b)
}

/// `a` is a better next focus than `b` (`isBetterCandidate`).
fn better(d: Direction, s: Edges, a: Edges, b: Edges) -> bool {
    if !candidate(d, s, a) {
        return false;
    }
    if !candidate(d, s, b) || beam_beats(d, s, a, b) {
        return true;
    }
    if beam_beats(d, s, b, a) {
        return false;
    }
    let weighted = |t| {
        let (m, n) = (major(d, s, t), minor(d, s, t));
        13.0 * m * m + n * n
    };
    weighted(a) < weighted(b)
}

/// Of `candidates`, the one the focus moves to from `from` in `d`.
pub fn nearest(
    d: Direction,
    from: Rect,
    candidates: impl IntoIterator<Item = (u32, Rect)>,
) -> Option<u32> {
    let s = edges(from);
    let mut best: Option<(u32, Edges)> = None;
    for (id, r) in candidates {
        let t = edges(r);
        if candidate(d, s, t) && best.is_none_or(|(_, b)| better(d, s, t, b)) {
            best = Some((id, t));
        }
    }
    best.map(|(id, _)| id)
}
