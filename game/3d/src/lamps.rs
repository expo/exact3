//! Local lights and the optional frame path (LLP 1183.007 L4).
use crate::clusters::{Grid, Light, CELLS};
use crate::producer::Solids;
use exact_game_core::math::{cos, Lerp};
use exact_game_core::{components, Owner, ViewId};
use exact_game_render_core::{
    Changes, Draw, FrameAt, FrameData, Placed, Posed, Records, Registrar, ViewMath,
};
use exact_gpu_device::Stages;

/// An unshadowed point light. Colour is linear, intensity candela and range metres.
/// Registration refuses nonfinite or negative light and negative range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub colour: [f32; 3],
    pub intensity: f32,
    pub range: f32,
}
impl Lamp {
    pub fn new(colour: [f32; 3], intensity: f32, range: f32) -> Self {
        Self {
            colour,
            intensity,
            range,
        }
    }
}
/// An unshadowed spot along the scope's negative Z axis. Cone half angles are
/// radians: full intensity through `inner`, smoothly zero at `outer`.
/// Refuses cones outside `0 <= inner < outer <= pi/2` and invalid light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub lamp: Lamp,
    pub inner: f32,
    pub outer: f32,
}
impl Spot {
    pub fn new(colour: [f32; 3], intensity: f32, range: f32, inner: f32, outer: f32) -> Self {
        Self {
            lamp: Lamp::new(colour, intensity, range),
            inner,
            outer,
        }
    }
}
components! { looks: [Lamp, Spot] }
pub(crate) const PART: u32 = 65533;
pub(crate) const CLASS: u64 = 127;
type Row = (Option<ViewId>, Owner, u32, Lamp, [f32; 2]);
#[derive(Default)]
pub(crate) struct Lamps {
    rows: Vec<Row>,
    views: Vec<(ViewId, Grid)>,
    #[cfg(debug_assertions)]
    pub work: ClusterWork,
    #[cfg(debug_assertions)]
    pub seed: Option<ClusterFault>,
}
/// Development counts since the last reset; no clock is a verdict.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClusterWork {
    pub visited: u64,
    pub reached: u64,
    pub written: u64,
    pub bytes: u64,
    pub candidates: u64,
    pub allocations: u64,
    pub writes: u64,
}
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum ClusterFault {
    EveryFrame,
    Instances,
    TickPose,
    NoFalloff,
    NoCone,
    IntensitySquared,
}
pub(crate) struct Hooks {
    pub register: fn(&mut Registrar<'_>),
    pub sync: fn(&mut Lamps, &Changes<'_>, &mut Records<'_>),
    pub frame: fn(&mut Lamps, &FrameAt, &mut FrameData<'_>, Option<crate::Shadows>),
    pub text: fn(&Lamps, &mut String),
    pub report: fn(&Posed<'_>, &ViewMath) -> Option<Placed>,
    pub forget: fn(&mut Lamps, ViewId),
}
pub(crate) static HOOKS: Hooks = Hooks {
    register: |r| {
        r.look::<Lamp>();
        r.look::<Spot>();
        r.frame_buffer(10, (160 + CELLS * 16) as u64, Stages::Fragment);
        r.frame_buffer(11, 256 * 64, Stages::Fragment);
    },
    sync: Lamps::sync,
    frame: Lamps::frame,
    text: |lamps, text| {
        text.push_str(crate::text::shader!("clusters.wgsl"));
        *text = text.replace(
            "var c = m[1].rgb;",
            "var c = m[1].rgb + lit_local(in, n, v, base, metallic, alpha);",
        );
        #[cfg(debug_assertions)]
        match lamps.seed {
            Some(ClusterFault::IntensitySquared) => {
                *text = text.replace(
                    "l.colour.rgb * l.colour.w * weight",
                    "l.colour.rgb * l.colour.w * l.colour.w * weight",
                )
            }
            Some(ClusterFault::NoFalloff) => {
                *text = text.replace("window * window / max(d2, 0.0001)", "window * window")
            }
            Some(ClusterFault::NoCone) => {
                *text = text.replace(
                    "smoothstep(l.direction.w, l.cone.x, dot(l.direction.xyz, -toward))",
                    "1.0",
                )
            }
            _ => {}
        }
        let _ = lamps;
    },
    report: |p, v| {
        if p.record.sort >> 56 != CLASS {
            return None;
        }
        let [x, y, d] = v.project(p.pose.translation)?;
        Some(
            Placed::new([x - 1.0, y - 1.0, x + 1.0, y + 1.0], d)
                .tint(p.record.words[0].to_le_bytes()),
        )
    },
    forget: |s, v| s.views.retain(|row| row.0 != v),
};
impl Solids {
    /// Enables local light looks and their per-view grid before registration.
    /// A producer that does not enable them links no clustering code or buffers.
    pub fn lamps(&mut self) {
        self.unregistered("lamps", 0);
        self.lamps = Some((Lamps::default(), &HOOKS));
    }
    #[cfg(debug_assertions)]
    pub fn cluster_work(&self) -> ClusterWork {
        self.lamps
            .as_ref()
            .map_or(ClusterWork::default(), |l| l.0.work)
    }
    #[cfg(debug_assertions)]
    pub fn clear_cluster_work(&mut self) {
        if let Some(l) = &mut self.lamps {
            l.0.work = ClusterWork::default();
        }
    }
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn cluster_seed(&mut self, seed: ClusterFault) {
        self.lamps.as_mut().expect("enable lamps").0.seed = Some(seed);
    }
}
impl Lamps {
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        let lamps = c
            .of::<Lamp>()
            .map(|(o, v)| (o, PART, v.map(|v| (*v, [-1.0, -1.0]))));
        let spots = c.of::<Spot>().map(|(o, v)| {
            (
                o,
                PART + 1,
                v.map(|v| {
                    let Spot { lamp, inner, outer } = *v;
                    assert!(
                        inner.is_finite()
                            && inner >= 0.0
                            && inner < outer
                            && outer <= core::f32::consts::FRAC_PI_2,
                        "L-cone: give finite half angles 0 <= inner < outer <= pi/2"
                    );
                    (lamp, [cos(outer).max(0.0), cos(inner)])
                }),
            )
        });
        let rows: Vec<_> = lamps.chain(spots).collect();
        for (_, _, v) in &rows {
            if let Some((
                Lamp {
                    colour,
                    intensity,
                    range,
                },
                _,
            )) = v
            {
                assert!(
                    colour
                        .iter()
                        .chain([intensity, range])
                        .all(|v| v.is_finite() && *v >= 0.0),
                    "L-values: give finite nonnegative colour, intensity and range"
                );
            }
        }
        for (owner, part, value) in rows {
            let key = (out.view(), owner, part);
            let at = self.rows.iter().position(|r| (r.0, &r.1, r.2) == key);
            match value {
                None => {
                    if let Some(n) = at {
                        self.rows.remove(n);
                        out.remove(owner, part);
                    }
                }
                Some((lamp, cone)) => {
                    let row = (key.0, owner.clone(), part, lamp, cone);
                    if let Some(n) = at {
                        self.rows[n] = row;
                    } else {
                        self.rows.push(row);
                    }
                    let colour = lamp.colour.map(|v| (v.min(1.0) * 255.0) as u8);
                    out.set(
                        owner,
                        part,
                        Draw::new(CLASS << 56).told_pose().words([
                            u32::from_le_bytes([colour[0], colour[1], colour[2], 255]),
                            0,
                        ]),
                    );
                }
            }
        }
    }
    fn frame(&mut self, at: &FrameAt, out: &mut FrameData<'_>, shadows: Option<crate::Shadows>) {
        let splits = shadows.map_or([0.0; 4], |s| crate::cascade::splits(&at.camera, &s));
        let mut lights = Vec::with_capacity(self.rows.len());
        for (scope, owner, part, lamp, cone) in &self.rows {
            if lamp.range == 0.0 || scope.is_some_and(|v| v != at.view) {
                continue;
            }
            if let Some((before, now)) = out.pair(*scope, owner, *part) {
                if before != now && at.phase < 1.0 {
                    out.moving();
                }
                let mut pose = before.lerp(now, at.phase);
                #[cfg(debug_assertions)]
                if self.seed == Some(ClusterFault::TickPose) {
                    pose = now;
                }
                let _ = &mut pose;
                lights.push(Light::new(*lamp, *cone, pose));
            }
        }
        if lights.len() > 256 {
            crate::clusters::nearest(at, &mut lights);
            #[cfg(debug_assertions)]
            if lights.len() > 256 {
                eprintln!(
                    "local lights: {} past 256; reduce lights reaching this view",
                    lights.len() - 256
                );
            }
            lights.truncate(256);
        }
        let n = self
            .views
            .iter()
            .position(|v| v.0 == at.view)
            .unwrap_or_else(|| {
                self.views.push((at.view, Grid::new()));
                self.views.len() - 1
            });
        let force = out.fresh();
        #[cfg(debug_assertions)]
        let force = force || self.seed == Some(ClusterFault::EveryFrame);
        self.views[n].1.update(at, lights, splits, out, force);
        #[cfg(debug_assertions)]
        {
            let work = self.views[n].1.work;
            self.work.visited += work.visited;
            self.work.reached += work.reached;
            self.work.written += work.written;
            self.work.bytes += work.bytes;
            self.work.candidates += work.candidates;
            self.work.allocations += work.allocations;
            self.work.writes += work.writes;
            if self.seed == Some(ClusterFault::Instances) {
                for n in 0..out.records() {
                    std::hint::black_box(n);
                    self.work.visited += 1;
                }
            }
        }
    }
}
