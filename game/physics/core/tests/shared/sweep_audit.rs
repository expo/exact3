//! Development-only work counts and poses on the intervals the step actually flew.
use super::*;

pub(crate) type ClampSample = (V, [usize; 2], Vec<Body>, Vec<Body>, u64, Vec<(usize, V)>);

#[derive(Clone, Copy)]
pub(crate) struct Meeting {
    pair: [EntityKey; 2],
    substep: u32,
    time: f32,
    normal: V,
    centres: [V; 2],
    mobile: [bool; 2],
    incoming: [(V, wide::Point); 2],
    redirected: bool,
    stopped: bool,
}

impl Meeting {
    pub(super) fn new(
        b: &[Body],
        f: &[Flight],
        ids: [usize; 2],
        substep: u32,
        time: f32,
        normal: V,
    ) -> Self {
        Self {
            pair: ids.map(|i| b[i].id),
            substep,
            time,
            normal,
            centres: ids.map(|i| b[i].p),
            mobile: ids.map(|i| b[i].dynamic() && !f[i].clamped),
            incoming: ids.map(|i| (b[i].v, audit_spin(&b[i]))),
            redirected: false,
            stopped: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Audit {
    pub law: Option<Vec<ClampSample>>,
    pub cost: Cost,
    pub clamps: Vec<Meeting>,
    pub watched_body: Option<EntityKey>,
    pub held_intervals: u64,
    pub redirections: Vec<(ManifoldKey, f32)>,
    pub record: Option<crate::capture::Capture>,
    pub counts: [u64; 5], // substeps, search entries, distance iterations, clamps, trial endpoints
}

fn prescribed_rate(owner: &Body, point: V) -> V {
    let arm = wide_vector(point) - owner.pose.translation.into();
    narrow_vector(wide_vector(owner.prescribed_linear) + audit_spin(owner).cross(arm))
}

impl Audit {
    pub(super) fn incoming(
        &self,
        d: &Derived,
        b: &[Body],
        flight: &[Flight],
        clock: f32,
    ) -> Result<Option<Vec<Body>>, StepError> {
        if self.law.is_none() {
            return Ok(None);
        }
        let mut input = b.to_vec();
        for (k, body) in input.iter_mut().enumerate() {
            if flight[k].clamped {
                *body = at_time(d, b, flight, (k, 0.), clock)?.0;
                if let Some((owner, _)) = flight[k].carrier {
                    let c = at_time(d, b, flight, (owner, 0.), clock)?.0;
                    body.v = prescribed_rate(&c, body.p);
                }
                body.rigid.motion_kind = MotionKind::KINEMATIC;
            }
        }
        Ok(Some(input))
    }
    pub(super) fn adjacent(
        &mut self,
        d: &Derived,
        b: &[Body],
        flight: &[Flight],
        ids: [usize; 2],
        t: f32,
    ) -> Result<(), StepError> {
        if let Some(record) = self.record.as_mut().filter(|_| self.law.is_some()) {
            let at = |t| paths::pair_at(d, b, flight, ids, [0.; 2], t).map(|p| p.map(|x| x.pose));
            record.adjacent(
                self.counts[0],
                ids.map(|i| b[i].id.index),
                t,
                [at(t)?, at(t.next_up())?],
            );
        }
        Ok(())
    }
    pub(super) fn motion(
        &mut self,
        d: &Derived,
        n: V,
        clock: f32,
        input: Option<Vec<Body>>,
        ids: [usize; 2],
        bodies: &[Body],
        flight: &[Flight],
    ) -> Result<(), StepError> {
        if let Some(hit) = self.clamps.last_mut() {
            hit.redirected = hit.incoming != ids.map(|i| (bodies[i].v, audit_spin(&bodies[i])));
            hit.stopped = (0..2).any(|e| hit.mobile[e] && flight[ids[e]].clamped);
        }
        if let (Some(samples), Some(input)) = (&mut self.law, input) {
            let output: Vec<Body> = (0..bodies.len())
                .map(|k| {
                    if !input[k].dynamic() {
                        return Ok(input[k]);
                    }
                    let mut b = bodies[k];
                    if flight[k].carrier.is_some() {
                        b.v = at_time(d, bodies, flight, (k, 0.), clock)?.0.v;
                    } else if flight[k].clamped && !flight[k].projected {
                        b.v = V::ZERO;
                    }
                    Ok(b)
                })
                .collect::<Result<_, StepError>>()?;
            let mut attachments = vec![];
            for i in ids {
                if input[i].dynamic() {
                    if let Some((owner, _)) = flight[i].carrier {
                        let c = at_time(d, bodies, flight, (owner, 0.), clock)?.0;
                        let p = at_time(d, bodies, flight, (i, 0.), clock)?.0.p;
                        attachments.push((i, prescribed_rate(&c, p)));
                    }
                }
            }
            samples.push((n, ids, input, output, self.counts[0], attachments));
        }
        Ok(())
    }
    /// A redirected flight can reach the material again. Repeating its final
    /// unresolved plane can stop the body once, after demonstrated travel.
    pub(crate) fn later_meetings(&self) -> u64 {
        let mut extra = 0;
        for (i, hit) in self.clamps.iter().enumerate() {
            let prior = self.clamps[..i]
                .iter()
                .filter(|e| e.pair == hit.pair && e.substep == hit.substep);
            let Some(last) = prior.clone().next_back() else {
                continue;
            };
            if prior.clone().count() > 3 {
                continue;
            }
            let incident = |e: &Meeting| wide_vector(e.centres[1]) - wide_vector(e.centres[0]);
            let travelled = |e: &Meeting| hit.time > e.time && incident(hit) != incident(e);
            let terminal =
                hit.stopped && !prior.clone().any(|e| e.stopped) && prior.clone().any(travelled);
            let changed_face = hit.normal != V::ZERO
                && prior.clone().all(|e| {
                    let alignment = if hit.normal.dot(e.normal) < 0. {
                        -e.normal
                    } else {
                        e.normal
                    };
                    e.normal != V::ZERO && (hit.normal - alignment).length() > 64. * f32::EPSILON
                });
            let mobile_pair = hit.mobile == [true; 2] && last.mobile == [true; 2];
            if terminal || travelled(last) && (changed_face || last.redirected || mobile_pair) {
                extra += 1;
            }
        }
        extra
    }
    pub(super) fn observing(&self) -> bool {
        self.record.is_some() || std::env::var_os("SWEEP_MOTION").is_some()
    }
    pub(super) fn interval(
        &mut self,
        d: &Derived,
        b: &[Body],
        flight: &[Flight],
        from: f32,
        to: f32,
    ) {
        if to > from
            && self.watched_body.is_some_and(|id| {
                b.iter()
                    .zip(flight)
                    .any(|(body, f)| body.id == id && f.clamped)
            })
        {
            self.held_intervals += 1;
        }
        self.cost.frame(self.counts[0], d, b, flight, from, to);
        if let Some(cap) = &mut self.record {
            // A nonzero projected velocity drifts freely, including intervals
            // on which that exact drift rounds to a single coordinate.
            // Absolute holds and exhausted stationary projections apply to the
            // whole interval. A unilateral moving plane acts only at the samples
            // where it actually changes the root's unconstrained placement.
            let fixed: Vec<_> = flight
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    f.carrier.is_none()
                        && (f.clamped
                            || f.projected
                                && b[i].v == V::ZERO
                                && at_time(d, b, flight, (i, 0.), from).unwrap().0.pose
                                    == at_time(d, b, flight, (i, 0.), to).unwrap().0.pose)
                })
                .collect();
            for (i, f) in flight.iter().enumerate() {
                if let Some((owner, anchor)) = f.carrier {
                    cap.attachment(b[i].id.index, b[owner].id.index, anchor.at);
                }
            }
            cap.flight(self.counts[0], from, to, |id, t| {
                let i = b.iter().position(|v| v.id.index == id)?;
                if flight.is_empty() {
                    let mut x = b[i];
                    x.drift(t).unwrap();
                    Some((x.pose, false))
                } else {
                    let p = at_time(d, b, flight, (i, 0.), t).unwrap().0.pose;
                    let mut held = fixed[i];
                    if let Some((_, anchor)) = flight[i].carrier {
                        let mut free = b[i];
                        if t > anchor.at {
                            free.unconstrained(t - anchor.at, flight[i]).unwrap();
                        }
                        held = p != free.pose;
                    }
                    Some((p, held))
                }
            });
        }
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        if self.counts[0] > 0 && std::env::var_os("PHYSICS_SWEEP_COUNTS").is_some() {
            let [steps, entries, iterations, clamps, probes] = self.counts;
            eprintln!("sweep-counts {steps} {entries} {iterations} {clamps} {probes}");
        }
    }
}
#[derive(Default)]
pub struct Cost {
    path: Option<Option<std::ffi::OsString>>,
    rows: Vec<(u64, u32, [f32; 7], [f32; 7], f32, f32, f32, f32)>,
}
impl Cost {
    pub(crate) fn reset(&mut self, sub: u64) {
        if self
            .path
            .get_or_insert_with(|| std::env::var_os("SWEEP_MOTION"))
            .is_some()
        {
            self.rows
                .push((sub, u32::MAX, [0.; 7], [0.; 7], 0., 0., 0., 0.));
        }
    }
    pub(crate) fn publish(&mut self, sub: u64) {
        if self
            .path
            .get_or_insert_with(|| std::env::var_os("SWEEP_MOTION"))
            .is_some()
        {
            self.rows
                .push((sub, u32::MAX - 1, [0.; 7], [0.; 7], 0., 0., 0., 0.));
        }
    }
    fn frame(&mut self, sub: u64, d: &Derived, b: &[Body], flight: &[Flight], from: f32, to: f32) {
        if self
            .path
            .get_or_insert_with(|| std::env::var_os("SWEEP_MOTION"))
            .is_none()
            || to <= from
        {
            return;
        }
        for (i, x) in b.iter().enumerate().filter(|(_, a)| a.dynamic()) {
            let at = |s| {
                if flight.is_empty() {
                    let mut v = *x;
                    v.drift(s).unwrap();
                    v.pose
                } else {
                    at_time(d, b, flight, (i, 0.), s).unwrap().0.pose
                }
            };
            let xyz = crate::capture::seven;
            let (start, end) = (xyz(at(from)), xyz(at(to)));
            let held = flight
                .get(i)
                .is_some_and(|f| (f.clamped || f.projected && start == end) && f.carrier.is_none());
            self.rows.push((
                sub,
                x.id.index,
                start,
                end,
                from,
                to,
                if held { to - from } else { 0. },
                if flight.get(i).is_some_and(|f| f.carrier.is_some()) {
                    to - from
                } else {
                    0.
                },
            ));
        }
    }
}
impl Drop for Cost {
    fn drop(&mut self) {
        use std::io::Write;
        let Some(Some(p)) = &self.path else { return };
        let mut out = std::io::BufWriter::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .unwrap(),
        );
        out.write_all(&(self.rows.len() as u32).to_le_bytes())
            .unwrap();
        for &(s, i, a, b, from, to, h, v) in &self.rows {
            out.write_all(&(s as u32).to_le_bytes()).unwrap();
            out.write_all(&i.to_le_bytes()).unwrap();
            for x in a.into_iter().chain(b).chain([from, to, h, v]) {
                out.write_all(&x.to_le_bytes()).unwrap();
            }
        }
    }
}

#[test]
fn extra_clamps_require_a_later_material_meeting() {
    let mut a = Audit::default();
    let pair = [0, 1].map(|index| EntityKey {
        index,
        generation: 0,
    });
    let first = Meeting {
        pair,
        substep: 0,
        time: 0.25,
        normal: V::Y,
        centres: [V::ZERO, V::Y],
        mobile: [false, true],
        incoming: [(V::ZERO, wide::Point::default()); 2],
        redirected: false,
        stopped: false,
    };
    let arrived = Meeting {
        time: 0.5,
        centres: [V::ZERO, V::X + V::Y],
        ..first
    };
    for (second, expected) in [
        (
            Meeting {
                normal: V::X,
                ..first
            },
            0,
        ),
        (
            Meeting {
                normal: V::X,
                time: 0.5,
                ..first
            },
            0,
        ),
        (
            Meeting {
                normal: -V::Y,
                ..arrived
            },
            0,
        ),
        (
            Meeting {
                normal: V::Y + V::X * f32::EPSILON,
                ..arrived
            },
            0,
        ),
        (
            Meeting {
                normal: V::Y + V::X * 0.00002,
                ..arrived
            },
            1,
        ),
    ] {
        a.clamps = vec![first, second];
        assert_eq!(a.later_meetings(), expected);
    }
    a.clamps = vec![
        Meeting {
            redirected: true,
            ..first
        },
        arrived,
    ];
    assert_eq!(a.later_meetings(), 1);
    a.clamps.push(Meeting {
        stopped: true,
        ..arrived
    });
    assert_eq!(a.later_meetings(), 2);
    a.clamps.push(Meeting {
        stopped: true,
        ..arrived
    });
    assert_eq!(a.later_meetings(), 2);
    let moving = Meeting {
        mobile: [true; 2],
        ..first
    };
    a.clamps = vec![
        moving,
        Meeting {
            mobile: [true; 2],
            ..arrived
        },
    ];
    assert_eq!(a.later_meetings(), 1);
    a.clamps[1].centres = [V::X, V::X + V::Y];
    assert_eq!(a.later_meetings(), 0);
}
