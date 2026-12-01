//! A source's motion over one tick, and what of it a body can reach.

use crate::part::Approach;
use crate::{check, round, Fault, Faults, SourceError, Window};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{Data, Entity};

/// How a source stands among a step's colliders. Its game states it where it
/// registers the source; a step that registers none reads none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Binding {
    /// The collider its parts report as: contacts, events and receipts name
    /// it, generation and all.
    pub collider: Entity,
    /// The kinematic root that carries it, whose accepted pose and target
    /// pose are its motion's two ends; none where it stands in the world's
    /// frame.
    pub root: Option<Entity>,
    /// The layers it is on.
    pub on: u32,
    /// The layers it meets.
    pub touches: u32,
    pub friction: f32,
    pub restitution: f32,
}

impl Binding {
    /// Whether it meets a collider on `on` that meets `touches`: each must
    /// meet a layer the other is on.
    pub fn meets(&self, on: u32, touches: u32) -> bool {
        self.on & touches != 0 && on & self.touches != 0
    }
}

/// The placement of a source's frame over one tick, as its game saved it: a
/// loaded game and a restored one give the tag the game that saved had,
/// with an advance still pending. Fixed geometry stands in the world's frame.
/// An advance is one rigid path at unit scale: the translation goes straight
/// and the rotation turns the shorter way. A jump has no path: contacts at
/// the old placement end and the new one is met without transit.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
#[data(name = "exact.collide.source_motion")]
pub enum SourceMotion {
    #[data(tag = 0)]
    Fixed,
    #[data(tag = 1)]
    Advance { previous: Pose, current: Pose },
    #[data(tag = 2)]
    Jump {
        /// None where the source first appears.
        previous: Option<Pose>,
        current: Pose,
    },
}

/// An end of the tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Start,
    End,
}

/// Where in a source's frame a body can meet it during a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// One window holding the body wherever the source is on its path.
    Path(Window),
    /// The windows at the two ends of a jump; no old one where the source
    /// first appears.
    Ends { old: Option<Window>, new: Window },
}

type P = [f64; 3];

/// A unit-scale placement in binary64, its rotation of unit length.
#[derive(Clone, Copy)]
struct Frame {
    t: P,
    q: [f64; 4],
}

impl Frame {
    fn of(pose: Pose) -> Option<Frame> {
        let (t, r, s) = (pose.translation, pose.rotation, pose.scale);
        let q = [r.x, r.y, r.z, r.w].map(f64::from);
        let length = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        let unit = (length - 1.).abs() <= 1e-4;
        let finite = [t.x, t.y, t.z].iter().all(|v| v.is_finite());
        (unit && finite && s == Vec3::ONE).then(|| Frame {
            t: [t.x, t.y, t.z].map(f64::from),
            q: q.map(|v| v / length),
        })
    }

    /// The point in the frame: the rotation undone on the point less the
    /// translation.
    fn relative(&self, p: P) -> P {
        let v = [0, 1, 2].map(|a| p[a] - self.t[a]);
        let (u, w) = ([-self.q[0], -self.q[1], -self.q[2]], self.q[3]);
        let cross = |a: P, b: P| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let (uv, uuv) = (cross(u, v), cross(u, cross(u, v)));
        [0, 1, 2].map(|a| v[a] + 2. * (w * uv[a] + uuv[a]))
    }
}

impl SourceMotion {
    /// The source's placement at an end of the tick; none at the start of a
    /// first appearance.
    pub fn placement(self, at: Endpoint) -> Option<Pose> {
        match (self, at) {
            (Self::Fixed, _) => Some(Pose::IDENTITY),
            (Self::Advance { previous, .. }, Endpoint::Start) => Some(previous),
            (Self::Jump { previous, .. }, Endpoint::Start) => previous,
            (Self::Advance { current, .. } | Self::Jump { current, .. }, Endpoint::End) => {
                Some(current)
            }
        }
    }

    fn frames(self, owner: Entity) -> Result<[Option<Frame>; 2], SourceError> {
        let frame = |at| match self.placement(at) {
            Some(pose) => Frame::of(pose)
                .map(Some)
                .ok_or(SourceError::Trajectory { owner }),
            None => Ok(None),
        };
        Ok([frame(Endpoint::Start)?, frame(Endpoint::End)?])
    }

    /// Refuses a motion that is no rigid path at unit scale.
    pub fn check(self, owner: Entity) -> Result<(), SourceError> {
        self.frames(owner).map(|_| ())
    }

    /// The check a revision makes before it keeps anything.
    pub(crate) fn admitted(self, owner: Entity, faults: Faults) -> Result<(), SourceError> {
        match faults.has(Fault::PathUnchecked) {
            true => Ok(()),
            false => self.check(owner),
        }
    }

    /// A point of the world in the source's frame at an end of the tick;
    /// none at the start of a first appearance, or where the motion does not
    /// pass [`SourceMotion::check`].
    pub fn relative(self, at: Endpoint, point: [f64; 3]) -> Option<[f64; 3]> {
        Frame::of(self.placement(at)?).map(|f| f.relative(point))
    }

    /// How a body whose lowest point goes from `lowest[0]` to `lowest[1]`
    /// in the world over the tick meets a platform of this source: measured
    /// in the source's frame, so a platform that rises under a still body is
    /// approached from above as one a body falls onto is. Across a jump, and
    /// where the source first appears, nothing descends.
    pub fn approach(self, lowest: [[f64; 3]; 2], held: bool, slop: f32) -> Option<Approach> {
        self.approach_with(lowest, held, slop, Faults::NONE)
    }

    #[doc(hidden)]
    pub fn approach_with(
        self,
        lowest: [[f64; 3]; 2],
        held: bool,
        slop: f32,
        faults: Faults,
    ) -> Option<Approach> {
        let end = self.relative(Endpoint::End, lowest[1])?;
        let start = match self {
            Self::Jump { .. } => end,
            _ => self.relative(Endpoint::Start, lowest[0])?,
        };
        let (bottom, descent) = match faults.has(Fault::WorldApproach) {
            true => (lowest[0][1], lowest[1][1] - lowest[0][1]),
            false => (start[1], end[1] - start[1]),
        };
        Some(Approach {
            bottom,
            descent,
            held,
            slop,
        })
    }

    /// Where in the source's frame a body can meet the source during the
    /// tick, given a box of the world that holds the body throughout it. On a
    /// path that is every place the box takes in the frame, wherever on its
    /// straight translation and on its turn the source is: the box at both
    /// ends under both rotations, widened by how far an arc of the turn
    /// leaves its chord and rounded outward. A sleeper the source crosses
    /// between the ends, or reaches only at the middle of a turn, is inside
    /// it. A jump gives the two ends apart.
    pub fn reach(self, owner: Entity, body: Window) -> Result<Reach, SourceError> {
        self.reach_with(owner, body, Faults::NONE)
    }

    #[doc(hidden)]
    pub fn reach_with(
        self,
        owner: Entity,
        body: Window,
        faults: Faults,
    ) -> Result<Reach, SourceError> {
        check(body, owner)?;
        let [start, end] = self.frames(owner)?;
        let end = end.expect("a motion ends somewhere");
        let (lo, hi) = (body.min, body.max);
        let ends = [(lo.x, hi.x), (lo.y, hi.y), (lo.z, hi.z)];
        let corner = |i: usize| -> P {
            [0, 1, 2].map(|a| {
                f64::from(if i >> a & 1 == 0 {
                    ends[a].0
                } else {
                    ends[a].1
                })
            })
        };
        // The box of a set of points, each widened by `pad` and rounded out.
        let window = |points: &[P], pad: f64| {
            let fold = |pick: fn(f64, f64) -> f64, from: f64| {
                [0, 1, 2].map(|a| points.iter().fold(from, |m, p| pick(m, p[a])))
            };
            let (min, max) = (
                fold(f64::min, f64::INFINITY),
                fold(f64::max, f64::NEG_INFINITY),
            );
            let out = |v: f64, up: bool| match (faults.has(Fault::WindowInward), up) {
                (true, _) => v as f32,
                (false, true) => round::above(v + pad),
                (false, false) => round::below(v - pad),
            };
            let (min, max) = (min.map(|v| out(v, false)), max.map(|v| out(v, true)));
            let finite = min.iter().chain(&max).all(|v| v.is_finite());
            finite
                .then(|| Window {
                    min: Vec3::new(min[0], min[1], min[2]),
                    max: Vec3::new(max[0], max[1], max[2]),
                })
                .ok_or(SourceError::Trajectory { owner })
        };
        // How far a binary32 rotation of a point this far out can differ
        // from the one taken here.
        let far = |points: &[P]| {
            let norm = |p: &P| p.iter().map(|v| v * v).sum::<f64>().sqrt();
            points.iter().map(norm).fold(0., f64::max)
        };
        let at = |frame: &Frame| -> Vec<P> { (0..8).map(|i| frame.relative(corner(i))).collect() };
        match (self, start) {
            (Self::Fixed, _) => Ok(Reach::Path(body)),
            (Self::Jump { .. }, old) => {
                let boxed = |frame: &Frame| {
                    let points = at(frame);
                    window(&points, far(&points) / 65536.)
                };
                if let (true, Some(old)) = (faults.has(Fault::JumpSwept), &old) {
                    let points: Vec<P> = at(old).into_iter().chain(at(&end)).collect();
                    return window(&points, far(&points) / 65536.).map(Reach::Path);
                }
                Ok(Reach::Ends {
                    old: old.as_ref().map(boxed).transpose()?,
                    new: boxed(&end)?,
                })
            }
            (Self::Advance { .. }, Some(start)) => {
                if faults.has(Fault::EndpointsOnly) {
                    let points = at(&end);
                    return window(&points, far(&points) / 65536.).map(Reach::Path);
                }
                // The box less each end's translation, under each end's
                // rotation: the corners of everything between.
                let mut points = Vec::with_capacity(32);
                for (turn, shift) in [(start, start), (start, end), (end, start), (end, end)] {
                    let frame = Frame {
                        t: shift.t,
                        q: turn.q,
                    };
                    points.extend(at(&frame));
                }
                let reach = far(&points);
                let half_turn_cosine = (0..4).map(|i| start.q[i] * end.q[i]).sum::<f64>().abs();
                let arc = match faults.has(Fault::ChordOnly) {
                    true => 0.,
                    false => reach * (1. - half_turn_cosine.min(1.)),
                };
                window(&points, arc + reach / 65536.).map(Reach::Path)
            }
            (Self::Advance { .. }, None) => Err(SourceError::Trajectory { owner }),
        }
    }
}
