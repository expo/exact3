//! Whether a path is, as its author wrote it, one closed rectangle along the
//! axes of user space (LLP 1187 D5).
//!
//! The pinned browser asks this of the path it keeps: points in single
//! precision, in the user space of the moment, taken through every change of
//! the matrix by that change's opposite. The recorder keeps the same few
//! points for the same question, so the answer comes from the coordinates
//! and the calls that authored the path, and travels with a dashed stroke as
//! a fact ([`crate::list::Op::AxisRectangle`]). No reader recovers it from
//! canvas coordinates.
use crate::geom::Matrix;

type P = [f32; 2];

fn single(v: f64) -> f32 {
    v.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
}

/// A path, as far as the question needs it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) enum Outline {
    /// No call has added to the path.
    #[default]
    Empty,
    /// One subpath of lines: its points, how many, and whether it is closed.
    Lines {
        points: [P; 5],
        count: u8,
        closed: bool,
    },
    /// Anything else: never the rectangle.
    Other,
}

impl Outline {
    pub fn move_to(&mut self, x: f64, y: f64) {
        *self = match *self {
            Outline::Empty
            | Outline::Lines {
                count: 1,
                closed: false,
                ..
            } => Outline::Lines {
                points: [[single(x), single(y)]; 5],
                count: 1,
                closed: false,
            },
            _ => Outline::Other,
        };
    }

    pub fn line_to(&mut self, x: f64, y: f64) {
        match self {
            Outline::Empty => self.move_to(x, y),
            Outline::Lines {
                points,
                count,
                closed: false,
            } if *count < 5 => {
                points[usize::from(*count)] = [single(x), single(y)];
                *count += 1;
            }
            _ => *self = Outline::Other,
        }
    }

    pub fn close(&mut self) {
        if let Outline::Lines { closed, .. } = self {
            *closed = true;
        }
    }

    /// A curve, or any call that is not a line.
    pub fn other(&mut self) {
        *self = Outline::Other;
    }

    /// `rect(x, y, w, h)` on a path that was `self`: the far corner is the
    /// sum in single precision, as the browser forms it.
    pub fn rect(self, x: f64, y: f64, w: f64, h: f64) -> Self {
        let (x, y) = (single(x), single(y));
        let (r, b) = (x + single(w), y + single(h));
        match self {
            Outline::Empty => Outline::Lines {
                points: [[x, y], [r, y], [r, b], [x, b], [x, y]],
                count: 4,
                closed: true,
            },
            _ => Outline::Other,
        }
    }

    /// The path after the matrix changed: each point through `m`, the
    /// opposite of the change, rounded to single precision and applied in
    /// it, in the form the browser's point mapping takes for a translation,
    /// a scale and any other matrix.
    pub fn through(&mut self, m: Matrix) {
        let Outline::Lines { points, count, .. } = self else {
            return;
        };
        let [a, b, c, d, e, f] = m.operands().map(single);
        for p in &mut points[..usize::from(*count)] {
            let [x, y] = *p;
            *p = if b != 0. || c != 0. {
                [(x * a + y * c) + e, (y * d + x * b) + f]
            } else if a != 1. || d != 1. {
                [x * a + e, y * d + f]
            } else {
                [x + e, y + f]
            };
        }
    }

    /// Four sides, closed, each with its ends exactly equal in one
    /// coordinate and apart in the other, the axes taken in turn.
    pub fn rectangle(&self) -> bool {
        let Outline::Lines {
            points: p,
            count,
            closed: true,
        } = *self
        else {
            return false;
        };
        if !(count == 4 || (count == 5 && p[4] == p[0])) {
            return false;
        }
        let along = |a: P, b: P, axis: usize| a[axis] != b[axis] && a[1 - axis] == b[1 - axis];
        (0..2).any(|first| (0..4).all(|i| along(p[i], p[(i + 1) % 4], (first + i) % 2)))
    }
}

/// The inverse the browser takes of a matrix it holds in double precision.
pub(crate) fn inverse(m: Matrix) -> Option<Matrix> {
    if !m.invertible() {
        return None;
    }
    if (m.a, m.b, m.c, m.d) == (1., 0., 0., 1.) {
        return Some(Matrix::new(1., 0., 0., 1., -m.e, -m.f));
    }
    let det = m.det();
    Some(Matrix::new(
        m.d / det,
        -m.b / det,
        -m.c / det,
        m.a / det,
        (m.c * m.f - m.d * m.e) / det,
        (m.b * m.e - m.a * m.f) / det,
    ))
}

/// A matrix's entries as the browser takes a call's arguments: each clamped
/// to single precision.
pub(crate) fn clamped(m: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = m.operands().map(|v| f64::from(single(v)));
    Matrix::new(a, b, c, d, e, f)
}
