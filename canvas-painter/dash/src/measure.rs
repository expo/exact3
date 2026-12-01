//! A subpath measured as the browser's path measure measures it (LLP 1187
//! D5), in the browser's arithmetic: single precision, in its order.
//!
//! The path is in user space, in single precision, as the browser's path
//! holds it. A line's chord is its length, `sqrt(dx * dx + dy * dy)`, each
//! operation rounded; a quadratic or cubic is halved in its parameter until
//! it is flat to half a unit over the matrix's larger column length or has
//! been halved eight times, and each half left gives the chord between its
//! ends, flat or not. A chord is added to the
//! running distance in single precision and kept only where the sum grew;
//! the sum after the last chord is the subpath's length. A distance lies in
//! the first chord that ends at or past it and takes the parameter
//! interpolated linearly across that chord.
//!
//! Pieces, chords and subpaths are read through [`crate::cursor`] alone. A
//! [`Walk`] looks distances up in order, so a stroke's lookups together
//! arrive at each chord and each piece once.
use crate::cursor::{Cursor, Held, Meter};
use exact_gpu_painter::{Exhausted, Path, PathVerb, Point, Transform};

type P = [f32; 2];

/// Flat enough at half a pixel of the stroke's scale.
const FLAT: f32 = 0.5;
/// The browser's stroker ignores a segment no longer than this over the
/// scale, in each coordinate.
const TEENY: f32 = 1. / 16384.;
/// The parameter's range in fixed point, and the shortest span halved.
const T_ONE: u32 = 0x3FFF_FFFF;
const T_SPAN: u32 = 1 << 10;
/// The halvings after which the browser takes a curve's chord, flat or not:
/// a curve gives at most 256 chords.
const DEPTH: u32 = 8;
/// The part of a rectangle's side its seam corner takes.
const TINY: f32 = 1. / 4096.;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Piece {
    Line([P; 2]),
    Quad([P; 3]),
    Cubic([P; 4]),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Chord {
    /// The running distance at the chord's end.
    pub distance: f32,
    pub piece: u32,
    /// The curve parameter at the chord's end, in fixed point.
    t: u32,
}

impl Chord {
    /// The parameter as the browser reads it back.
    fn parameter(self) -> f32 {
        self.t as f32 * (1. / T_ONE as f32)
    }
}

/// What a stored piece or chord costs of the allowance, in points.
const PIECE_POINTS: usize = size_of::<Piece>().div_ceil(size_of::<Point>());
const CHORD_POINTS: usize = size_of::<Chord>().div_ceil(size_of::<Point>());

#[derive(Debug, Default)]
pub(crate) struct Measured {
    pub(crate) pieces: Held<Piece>,
    pub(crate) chords: Held<Chord>,
    length: f32,
    pub closed: bool,
    /// The first and last pieces, kept as they are stored.
    ends: Option<(Piece, Piece)>,
}

/// The browser's length of a vector: single precision, and double only
/// where the squares leave its range.
fn length(dx: f32, dy: f32) -> f32 {
    let squares = dx * dx + dy * dy;
    if squares.is_finite() {
        squares.sqrt()
    } else {
        (f64::from(dx) * f64::from(dx) + f64::from(dy) * f64::from(dy)).sqrt() as f32
    }
}

fn distance(a: P, b: P) -> f32 {
    length(a[0] - b[0], a[1] - b[1])
}

fn mix(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn half_quad([a, b, c]: [P; 3]) -> [[P; 3]; 2] {
    let (ab, bc) = (mix(a, b, 0.5), mix(b, c, 0.5));
    let m = mix(ab, bc, 0.5);
    [[a, ab, m], [m, bc, c]]
}

fn half_cubic([a, b, c, d]: [P; 4]) -> [[P; 4]; 2] {
    let (ab, bc, cd) = (mix(a, b, 0.5), mix(b, c, 0.5), mix(c, d, 0.5));
    let (abc, bcd) = (mix(ab, bc, 0.5), mix(bc, cd, 0.5));
    let m = mix(abc, bcd, 0.5);
    [[a, ab, abc, m], [m, bcd, cd, d]]
}

/// The quadratic's middle against its chord's, in the larger coordinate.
fn quad_curvy([a, b, c]: [P; 3], tolerance: f32) -> bool {
    let off = |i: usize| (b[i] * 0.5 - (a[i] + c[i]) * 0.5 * 0.5).abs();
    off(0).max(off(1)) > tolerance
}

/// Each control point against the chord's third, in the larger coordinate.
fn cubic_curvy([a, b, c, d]: [P; 4], tolerance: f32) -> bool {
    let off = |p: P, t: f32| {
        let on = mix(a, d, t);
        (on[0] - p[0]).abs().max((on[1] - p[1]).abs()) > tolerance
    };
    off(b, 1. / 3.) || off(c, 2. / 3.)
}

/// The larger coordinate distance of `p` from `q`.
fn apart(p: Point, q: Point) -> f32 {
    (p[0] - q[0]).abs().max((p[1] - q[1]).abs())
}

type D = [f64; 2];

fn lerp(a: D, b: D, t: f64) -> D {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

impl Piece {
    fn wide(p: P) -> D {
        p.map(f64::from)
    }

    /// The point at `t`: a line's as the browser interpolates it, a curve's
    /// on the curve itself.
    fn at(&self, t: f32) -> D {
        let w = Self::wide;
        let s = f64::from(t);
        match *self {
            Self::Line([a, b]) => w(mix(a, b, t)),
            Self::Quad([a, b, c]) => lerp(lerp(w(a), w(b), s), lerp(w(b), w(c), s), s),
            Self::Cubic([a, b, c, d]) => {
                let (ab, bc, cd) = (
                    lerp(w(a), w(b), s),
                    lerp(w(b), w(c), s),
                    lerp(w(c), w(d), s),
                );
                lerp(lerp(ab, bc, s), lerp(bc, cd, s), s)
            }
        }
    }

    /// The control points of the piece between `t0` and `t1`, as a cubic.
    pub(crate) fn between(&self, t0: f64, t1: f64) -> [D; 4] {
        let w = Self::wide;
        let cubic = match *self {
            Self::Line([a, b]) => [
                w(a),
                lerp(w(a), w(b), 1. / 3.),
                lerp(w(a), w(b), 2. / 3.),
                w(b),
            ],
            Self::Quad([a, b, c]) => [
                w(a),
                lerp(w(a), w(b), 2. / 3.),
                lerp(w(c), w(b), 2. / 3.),
                w(c),
            ],
            Self::Cubic(p) => p.map(w),
        };
        let at = |t: f64| {
            let [a, b, c, d] = cubic;
            let (ab, bc, cd) = (lerp(a, b, t), lerp(b, c, t), lerp(c, d, t));
            lerp(lerp(ab, bc, t), lerp(bc, cd, t), t)
        };
        // A cubic's restriction keeps its end points and its derivative
        // there, scaled by the span.
        let derivative = |t: f64| {
            let [a, b, c, d] = cubic;
            let s = 1. - t;
            let k = [3. * s * s, 6. * s * t, 3. * t * t];
            [0, 1].map(|i| k[0] * (b[i] - a[i]) + k[1] * (c[i] - b[i]) + k[2] * (d[i] - c[i]))
        };
        let (p0, p1) = (at(t0), at(t1));
        let (d0, d1, h) = (derivative(t0), derivative(t1), (t1 - t0) / 3.);
        [
            p0,
            [p0[0] + d0[0] * h, p0[1] + d0[1] * h],
            [p1[0] - d1[0] * h, p1[1] - d1[1] * h],
            p1,
        ]
    }
}

/// The scale the browser measures and strokes at: the matrix's larger
/// column length.
fn scale_of(t: Transform) -> f32 {
    let [a, b, c, d, _, _] = t.0;
    let scale = length(a, b).max(length(c, d));
    if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    }
}

/// One piece being measured: the running distance and what its chords say.
struct Cut<'a> {
    distance: f32,
    piece: u32,
    tolerance: f32,
    meter: &'a mut Meter,
}

impl Measured {
    /// The subpaths `authored` gives, the verbs of a path in user space,
    /// measured at the scale of `t`, each verb, piece and chord paid for
    /// from `meter`.
    pub fn contours(
        mut authored: Cursor<'_, PathVerb>,
        t: Transform,
        meter: &mut Meter,
    ) -> Result<Held<Self>, Exhausted> {
        let tolerance = FLAT * (1. / scale_of(t));
        let mut out = Held::default();
        let mut current = Self::default();
        // The subpath's start, the path's last point, and the last point
        // the measure kept: a piece begins there, as the browser's does.
        let (mut start, mut at, mut kept): (Option<P>, Option<P>, Option<P>) = (None, None, None);
        let finish = |m: &mut Self, out: &mut Held<Self>, meter: &mut Meter| {
            let done = std::mem::take(m);
            if !done.pieces.is_empty() && done.length.is_finite() {
                out.push(done, 1, meter)?;
            }
            Ok::<_, Exhausted>(())
        };
        while let Some(verb) = authored.next(meter)? {
            // The verb's control points after its first, and its kind.
            let (b, c, end, curve) = match *verb {
                PathVerb::Move(p) => {
                    finish(&mut current, &mut out, meter)?;
                    (start, at, kept) = (Some(p), Some(p), Some(p));
                    continue;
                }
                PathVerb::Close => {
                    if let (Some(s), Some(k)) = (start, kept)
                        && !current.pieces.is_empty()
                    {
                        // From the last point kept, as the browser closes.
                        current.push([k, s, s, s], Piece::Line([k, s]), tolerance, meter)?;
                        current.closed = true;
                        finish(&mut current, &mut out, meter)?;
                    }
                    (at, kept) = (start, start);
                    continue;
                }
                PathVerb::Line(p) => (p, p, p, 0),
                PathVerb::Quad(b, p) => (b, p, p, 1),
                PathVerb::Cubic(b, c, p) => (b, c, p, 2),
                // A rounded corner the adapter never records: its chord.
                PathVerb::QuarterArc(o, _, b) => {
                    let end = [o[0] + b[0], o[1] + b[1]];
                    (end, end, end, 0)
                }
            };
            let from = at.unwrap_or(b);
            if start.is_none() {
                (start, kept) = (Some(from), Some(from));
            }
            // Measured from the path's last point, stored from the last
            // point kept: a piece too short to add to the length leaves no
            // point, as in the browser's measure.
            let k = kept.unwrap_or(from);
            let stored = match curve {
                0 => Piece::Line([k, end]),
                1 => Piece::Quad([k, b, end]),
                _ => Piece::Cubic([k, b, c, end]),
            };
            if current.push([from, b, c, end], stored, tolerance, meter)? {
                kept = Some(end);
            }
            at = Some(end);
        }
        finish(&mut current, &mut out, meter)?;
        Ok(out)
    }

    /// The corner the browser adds at the seam of a closed rectangle whose
    /// pattern is on at both its ends: a 4096th of the last side, the seam,
    /// and a 4096th of the first, an open subpath dashed in its turn.
    pub fn corner(&self, meter: &mut Meter) -> Result<Option<Self>, Exhausted> {
        let Some((Piece::Line([seam, after]), Piece::Line([before, _]))) = self.ends else {
            return Ok(None);
        };
        let toward = |p: P| [0, 1].map(|i| seam[i] - (seam[i] - p[i]) * TINY);
        let (a, b) = (toward(before), toward(after));
        let mut m = Self::default();
        m.push([a, seam, seam, seam], Piece::Line([a, seam]), FLAT, meter)?;
        m.push([seam, b, b, b], Piece::Line([seam, b]), FLAT, meter)?;
        Ok(Some(m))
    }

    /// Measure a piece through `measured`, its points as the path has them,
    /// and keep it, as `stored`, where it added to the length.
    fn push(
        &mut self,
        measured: [P; 4],
        stored: Piece,
        tolerance: f32,
        meter: &mut Meter,
    ) -> Result<bool, Exhausted> {
        let mut cut = Cut {
            distance: self.length,
            piece: self.pieces.len() as u32,
            tolerance,
            meter,
        };
        let [a, b, c, _] = measured;
        match stored {
            Piece::Line(_) => self.chord(&mut cut, distance(a, b), T_ONE)?,
            Piece::Quad(_) => self.quad(&mut cut, [a, b, c], [0, T_ONE], 0)?,
            Piece::Cubic(_) => self.cubic(&mut cut, measured, [0, T_ONE], 0)?,
        }
        let grew = cut.distance > self.length;
        if grew {
            self.length = cut.distance;
            self.pieces.push(stored, PIECE_POINTS, meter)?;
            self.ends = Some((self.ends.map_or(stored, |(first, _)| first), stored));
        }
        Ok(grew)
    }

    /// A chord of length `d` ending at parameter `t`: a step, whether or not
    /// a long subpath's length absorbs it.
    fn chord(&mut self, cut: &mut Cut<'_>, d: f32, t: u32) -> Result<(), Exhausted> {
        cut.meter.step()?;
        let before = cut.distance;
        cut.distance += d;
        if cut.distance > before {
            let chord = Chord {
                distance: cut.distance,
                piece: cut.piece,
                t,
            };
            self.chords.push(chord, CHORD_POINTS, cut.meter)?;
        }
        Ok(())
    }

    /// A quadratic over the parameters `t`, halved `depth` times so far.
    /// The depth is asked first, as the browser asks it.
    fn quad(
        &mut self,
        cut: &mut Cut<'_>,
        q: [P; 3],
        [t0, t1]: [u32; 2],
        depth: u32,
    ) -> Result<(), Exhausted> {
        cut.meter.step()?;
        if depth < DEPTH && t1 - t0 >= T_SPAN && quad_curvy(q, cut.tolerance) {
            let half = (t0 + t1) >> 1;
            let [a, b] = half_quad(q);
            self.quad(cut, a, [t0, half], depth + 1)?;
            self.quad(cut, b, [half, t1], depth + 1)
        } else {
            self.chord(cut, distance(q[0], q[2]), t1)
        }
    }

    /// A cubic, as [`Self::quad`].
    fn cubic(
        &mut self,
        cut: &mut Cut<'_>,
        c: [P; 4],
        [t0, t1]: [u32; 2],
        depth: u32,
    ) -> Result<(), Exhausted> {
        cut.meter.step()?;
        if depth < DEPTH && t1 - t0 >= T_SPAN && cubic_curvy(c, cut.tolerance) {
            let half = (t0 + t1) >> 1;
            let [a, b] = half_cubic(c);
            self.cubic(cut, a, [t0, half], depth + 1)?;
            self.cubic(cut, b, [half, t1], depth + 1)
        } else {
            self.chord(cut, distance(c[0], c[3]), t1)
        }
    }

    /// The subpath's length: the running distance after its last chord.
    pub fn length(&self) -> f32 {
        self.length
    }

    /// A walk from the subpath's start, its points moved by `shift`.
    pub fn walk(&self, shift: [f64; 2]) -> Walk<'_> {
        Walk {
            length: self.length,
            chords: self.chords.cursor(),
            before: None,
            pieces: self.pieces.cursor(),
            shift,
        }
    }
}

/// A place along a measured subpath. Distances are looked up in order, each
/// from where the last lookup ended, so a subpath's lookups together arrive
/// at each of its chords and pieces once.
pub(crate) struct Walk<'a> {
    length: f32,
    chords: Cursor<'a, Chord>,
    /// The chord before the one the cursor stands on.
    before: Option<Chord>,
    pieces: Cursor<'a, Piece>,
    shift: [f64; 2],
}

impl Walk<'_> {
    /// The chord at distance `d`, the first that ends at or past it, and
    /// the parameter there, interpolated across the chord as the browser
    /// interpolates it.
    pub(crate) fn locate(
        &mut self,
        d: f32,
        meter: &mut Meter,
    ) -> Result<Option<(Chord, f32)>, Exhausted> {
        loop {
            let here = self.chords.here();
            if here.is_some_and(|c| c.distance >= d) || self.chords.next(meter)?.is_none() {
                break;
            }
            #[cfg(test)]
            {
                meter.visits += 1;
            }
            self.before = here.copied().or(self.before);
        }
        let Some(&chord) = self.chords.here() else {
            return Ok(None);
        };
        let (d0, t0) = match self.before {
            Some(b) if b.piece == chord.piece => (b.distance, b.parameter()),
            Some(b) => (b.distance, 0.),
            None => (0., 0.),
        };
        let t = t0 + (chord.parameter() - t0) * (d - d0) / (chord.distance - d0);
        Ok(Some((chord, t)))
    }

    /// The piece at `index`, which no lookup has yet passed.
    pub(crate) fn piece(&mut self, index: u32, meter: &mut Meter) -> Result<Piece, Exhausted> {
        while self.pieces.passed() <= index as usize && self.pieces.next(meter)?.is_some() {}
        Ok(*self.pieces.here().expect("a chord's piece"))
    }

    fn moved(&self, p: D) -> Point {
        [(p[0] + self.shift[0]) as f32, (p[1] + self.shift[1]) as f32]
    }

    /// The subpath from distance `start` to `stop`, as the browser's path
    /// measure gives a segment: its first point, then each piece between. A
    /// curve is flattened at the painter's tolerance under `t`; each point
    /// is paid for from `meter`. Nothing where `stop` is before `start`.
    pub fn segment(
        &mut self,
        start: f32,
        stop: f32,
        t: Transform,
        meter: &mut Meter,
    ) -> Result<Vec<Point>, Exhausted> {
        let (start, stop) = (start.max(0.), stop.min(self.length));
        let mut out = vec![];
        // Nothing where the stop is before the start, or either is not a
        // number.
        let ordered = start <= stop;
        if !ordered {
            return Ok(out);
        }
        let Some((from, mut t0)) = self.locate(start, meter)? else {
            return Ok(out);
        };
        let mut piece = self.piece(from.piece, meter)?;
        meter.pay(1)?;
        out.push(self.moved(piece.at(t0)));
        let Some((to, t1)) = self.locate(stop, meter)? else {
            return Ok(out);
        };
        let mut index = from.piece;
        loop {
            let last = index >= to.piece;
            let end = if last { t1 } else { 1. };
            if t0 != end {
                self.add(piece, t0, end, &mut out, t, meter)?;
            }
            if last {
                return Ok(out);
            }
            index += 1;
            piece = self.piece(index, meter)?;
            t0 = 0.;
        }
    }

    /// The piece from `t0` to `t1`, after its first point.
    fn add(
        &self,
        piece: Piece,
        t0: f32,
        t1: f32,
        out: &mut Vec<Point>,
        t: Transform,
        meter: &mut Meter,
    ) -> Result<(), Exhausted> {
        let end = match piece {
            Piece::Line([_, b]) if t1 == 1. => self.moved(Piece::wide(b)),
            _ => self.moved(piece.at(t1)),
        };
        if let Piece::Line(_) = piece {
            meter.pay(1)?;
            out.push(end);
            return Ok(());
        }
        let [p0, p1, p2, p3] = piece
            .between(f64::from(t0), f64::from(t1))
            .map(|p| self.moved(p));
        let mut curve = Path::new();
        curve
            .move_to(p0[0], p0[1])
            .cubic_to(p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]);
        // One move and one curve flatten to one run of points.
        let flat = curve.user_contours_within(t, &mut meter.left)?;
        if let [flat] = &flat[..] {
            out.extend_from_slice(flat.points.get(1..).unwrap_or_default());
        }
        if let Some(last) = out.last_mut() {
            *last = end;
        }
        Ok(())
    }
}

/// A run as the browser's stroker takes it. A leg it takes for no segment
/// (within 1/4096 of a unit over four times the scale, in each coordinate)
/// is dropped as it drops it, keeping the earlier point: a dash that ends
/// within the rounding of a vertex neither turns there nor takes the join.
pub(crate) fn tidy(points: &mut Vec<Point>, t: Transform) {
    let teeny = TEENY / scale_of(t);
    points.dedup_by(|b, a| apart(*a, *b) <= teeny);
    if let [p] = points[..] {
        points.push(p);
    }
}

#[cfg(test)]
#[path = "measure_tests.rs"]
mod tests;
