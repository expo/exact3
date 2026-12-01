//! A pattern laid along a path as the browser's dash effect lays it (LLP
//! 1187 D5): its arithmetic, its order and its comparisons.
use crate::cursor::{Cursor, Held, Meter};
use crate::measure::{Measured, tidy};
use exact_canvas_painter::dashes::{Centreline, Pattern, Refusal, Stroke};
use exact_gpu_painter::{Allowance, Contour, Exhausted, Point, Transform};

/// A pattern: its lengths and their sum, in single precision as the browser
/// keeps them, each clamped to its range and the sum added in order.
#[derive(Default)]
pub(crate) struct Dash {
    intervals: Held<f32>,
    period: f32,
}

fn single(n: f64) -> f32 {
    n.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
}

/// Where a pattern starts on every subpath: the interval the offset falls
/// in, what is left of it, and the offset reduced by the pattern's sum.
struct Phase<'a> {
    /// Standing on the interval.
    at: Cursor<'a, f32>,
    index: usize,
    left: f32,
    offset: f32,
}

/// How a stroke is cut, beside its path.
#[derive(Clone, Copy)]
struct Frame {
    /// A zero-length dash takes a cap.
    caps: bool,
    matrix: Transform,
    shift: [f64; 2],
}

impl Dash {
    pub fn new(lengths: impl Iterator<Item = f64>) -> Option<Self> {
        let (mut period, mut sound) = (0f32, true);
        let intervals: Held<f32> = Held::paid(lengths, |n| {
            sound &= n >= 0.;
            let length = single(n);
            period += length;
            length
        });
        (intervals.len().is_multiple_of(2) && sound).then_some(Self { intervals, period })
    }

    /// A sum that is zero or past single precision dashes nothing: the
    /// stroke is drawn whole.
    pub fn active(&self) -> bool {
        self.period > 0. && self.period.is_finite()
    }

    /// The browser's start: the offset is reduced by the period, a negative
    /// one counted back from it, and the intervals are passed in order
    /// while the offset is past one or at the end of one above zero.
    fn phase(&self, offset: f64, meter: &mut Meter) -> Result<Phase<'_>, Exhausted> {
        let period = self.period;
        let mut phase = single(offset);
        if phase < 0. {
            phase = -phase;
            if phase > period {
                phase %= period;
            }
            phase = period - phase;
            if phase == period {
                phase = 0.;
            }
        } else if phase >= period {
            phase %= period;
        }
        let offset = phase;
        let (mut at, mut index) = (self.intervals.cursor(), 0);
        while let Some(&gap) = at.next(meter)? {
            if phase > gap || (phase == gap && gap != 0.) {
                phase -= gap;
                index += 1;
            } else {
                let left = gap - phase;
                return Ok(Phase {
                    at,
                    index,
                    left,
                    offset,
                });
            }
        }
        // The sum's rounding left the offset past every interval.
        let mut at = self.intervals.cursor();
        let left = at.next(meter)?.copied().unwrap_or(0.);
        Ok(Phase {
            at,
            index: 0,
            left,
            offset,
        })
    }

    /// Whether a closed rectangle of perimeter `length` takes its seam
    /// corner: the pattern, begun in a dash, ends inside one or at the end
    /// of one. The browser's sequence: the perimeter and the offset added
    /// and reduced by the sum, the intervals subtracted while the remainder
    /// is past one, and a pattern run out taken as ended exactly.
    fn corner(&self, length: f32, start: &Phase<'_>, meter: &mut Meter) -> Result<bool, Exhausted> {
        if !start.index.is_multiple_of(2) {
            return Ok(false);
        }
        let mut end = (length + start.offset) % self.period;
        let (mut at, mut index) = (self.intervals.cursor(), 0usize);
        loop {
            let Some(&gap) = at.next(meter)? else {
                end = 0.;
                break;
            };
            // Not past the interval, or not a number: the pattern stops here.
            if end > gap {
                end -= gap;
                index += 1;
            } else {
                break;
            }
        }
        Ok(index.is_multiple_of(2) == (end > 0.))
    }

    /// The dashes of a path's subpaths. A path that is one closed rectangle
    /// along the axes is dashed as its four sides, open at the seam, and a
    /// pattern on at both its ends adds the seam's corner, dashed in its
    /// turn from the transitions the sides left.
    fn cuts(
        &self,
        contours: &Held<Measured>,
        rectangle: bool,
        offset: f64,
        frame: Frame,
        meter: &mut Meter,
    ) -> Result<Cuts, Refusal> {
        let start = self.phase(offset, meter)?;
        let mut out = Cuts::default();
        #[cfg(debug_assertions)]
        let before = meter.transitions();
        let rectangle = rectangle && contours.len() == 1;
        let mut contours = contours.cursor();
        while let Some(c) = contours.next(meter)? {
            let sides = rectangle && c.closed;
            self.contour(c, c.closed && !sides, &start, frame, meter, &mut out)?;
            if sides
                && self.corner(c.length(), &start, meter)?
                && let Some(corner) = c.corner(meter)?
            {
                self.contour(&corner, false, &start, frame, meter, &mut out)?;
            }
        }
        #[cfg(debug_assertions)]
        {
            out.events = before - meter.transitions();
        }
        Ok(out)
    }

    /// One subpath, as the browser's dash effect cuts a contour. The
    /// running distance is double precision and starts at zero; each
    /// interval is added to it as it is taken; an interval is taken while
    /// the distance is less than the subpath's length. An on interval is
    /// the measure's segment between the distance and the distance plus the
    /// interval, each rounded to single precision. On a closed subpath
    /// begun in a dash the first dash is held back and added last, to the
    /// dash the last interval made where it made one, and alone otherwise.
    fn contour(
        &self,
        c: &Measured,
        closed: bool,
        start: &Phase<'_>,
        frame: Frame,
        meter: &mut Meter,
        out: &mut Cuts,
    ) -> Result<(), Refusal> {
        let length = f64::from(c.length());
        // Even the complete periods alone would exceed what the stroke has
        // left: refused before the first cut.
        let periods = meter.transitions() / self.intervals.len() + 2;
        if length / f64::from(self.period) > periods as f64 {
            return Err(Refusal::Transitions);
        }
        let mut walk = c.walk(frame.shift);
        let mut segment = |from: f64, to: f64, meter: &mut Meter| {
            walk.segment(from as f32, to as f32, frame.matrix, meter)
        };
        let (mut intervals, mut index) = (start.at, start.index);
        let on = |index: usize| index.is_multiple_of(2);
        // Cut first, while the walk is at the start: the same segment the
        // browser asks for last.
        let held = match closed && on(index) {
            true => Some(segment(0., f64::from(start.left), meter)?),
            false => None,
        };
        let mut behind = closed;
        // The dash the last interval made, not yet a run: the held one may
        // join it.
        let mut last: Option<Vec<Point>> = None;
        let (mut distance, mut interval) = (0f64, f64::from(start.left));
        while distance < length {
            meter.transition()?;
            if let Some(points) = last.take() {
                out.keep(points, frame);
            }
            if on(index) && !behind {
                last = Some(segment(distance, distance + interval, meter)?);
            }
            distance += interval;
            behind = false;
            index = (index + 1) % self.intervals.len();
            interval = f64::from(intervals.around(meter)?.copied().unwrap_or(0.));
        }
        match (last, held) {
            (Some(mut points), Some(first)) => {
                points.extend_from_slice(first.get(1..).unwrap_or_default());
                out.keep(points, frame);
            }
            (Some(points), None) | (None, Some(points)) => out.keep(points, frame),
            (None, None) => {}
        }
        Ok(())
    }

    /// The centreline of `stroke`, cut.
    fn centreline(&self, stroke: &Stroke<'_>, meter: &mut Meter) -> Result<Centreline, Refusal> {
        let contours = Measured::contours(Cursor::authored(stroke), stroke.matrix, meter)?;
        let frame = Frame {
            caps: stroke.caps,
            matrix: stroke.matrix,
            shift: stroke.shift,
        };
        let cut = self.cuts(&contours, stroke.rectangle, stroke.offset, frame, meter)?;
        Ok(Centreline {
            runs: cut.runs,
            dots: cut.dots,
        })
    }
}

#[derive(Default, Debug)]
struct Cuts {
    runs: Vec<Contour>,
    dots: Vec<Point>,
    #[cfg(debug_assertions)]
    events: usize,
}

impl Cuts {
    /// Keep a segment the measure gave: a run, or where it has no length
    /// the point of a cap.
    fn keep(&mut self, mut points: Vec<Point>, frame: Frame) {
        if let [p] = points[..] {
            if frame.caps {
                self.dots.push(p);
            }
            return;
        }
        if !points.is_empty() {
            tidy(&mut points, frame.matrix);
            self.runs.push(Contour {
                points,
                closed: false,
            });
        }
    }
}

impl Pattern for Dash {
    /// Cut the centreline before caps and joins are expanded: each subpath
    /// is measured and cut in user space, as the browser cuts it, and its
    /// dashes are given in stroke space.
    fn cut(&self, stroke: &Stroke<'_>, left: &mut Allowance) -> Result<Centreline, Refusal> {
        let mut meter = Meter::new(Allowance(left.0));
        let cut = self.centreline(stroke, &mut meter);
        left.0 = meter.left.0;
        cut
    }
}

#[cfg(test)]
#[path = "dash_tests.rs"]
mod tests;
