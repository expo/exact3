//! Local lights and the optional frame path (LLP 1183.007 L4).
use crate::clusters::{Grid, Light, CELLS};
use crate::producer::Solids;
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::Replaced;
use exact_game_core::math::{cos, Lerp};
use exact_game_core::{components, Owner, ViewId};
use exact_game_render_core::{
    Changes, Draw, FrameAt, FrameData, FramePosePair, Placed, Posed, Records, Registrar, ViewMath,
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
pub(crate) const CLASS: u64 = 127;
pub(crate) type RowKey = (Option<ViewId>, Owner, u32);
type RowVal = (Lamp, [f32; 2], FramePosePair);
#[derive(Default)]
#[doc(hidden)]
pub struct Lamps {
    rows: Vec<Option<(RowKey, RowVal)>>,
    by_key: Vec<(RowKey, usize)>,
    live: usize,
    views: Vec<(ViewId, Grid)>,
    pub(crate) shadow_tiles: Vec<(RowKey, [f32; 2])>,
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
    AdmitEveryFrame,
    Instances,
    TickPose,
    NoFalloff,
    NoCone,
    IntensitySquared,
}
type SocketPose<'a> =
    dyn FnMut(Option<ViewId>, &Owner) -> Option<Option<exact_game_asset::skeleton::Matrix>> + 'a;
type SocketFrame =
    fn(&mut Lamps, &FrameAt, &mut FrameData<'_>, Option<crate::Shadows>, &mut SocketPose<'_>);
#[doc(hidden)]
pub struct Hooks {
    pub register: fn(&mut Registrar<'_>),
    pub sync: fn(&mut Lamps, &Changes<'_>, &mut Records<'_>),
    pub frame: fn(&mut Lamps, &FrameAt, &mut FrameData<'_>, Option<crate::Shadows>),
    #[cfg(not(exact_baked_shaders))]
    pub text: fn(&Lamps, &mut String),
    pub report: fn(&Posed<'_>, &ViewMath) -> Option<Placed>,
    pub forget: fn(&mut Lamps, ViewId),
    pub socket_frame: Option<SocketFrame>,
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
    socket_frame: None,
    #[cfg(not(exact_baked_shaders))]
    text: |lamps, text| {
        text.push_str(crate::text::shader!("clusters.wgsl"));
        *text = text.replaced(
            "var c = m[1].rgb;",
            "var c = m[1].rgb + lit_local(in, n, v, base, metallic, alpha);",
        );
        #[cfg(debug_assertions)]
        match lamps.seed {
            Some(ClusterFault::IntensitySquared) => {
                *text = text.replaced(
                    "l.colour.rgb * l.colour.w * weight",
                    "l.colour.rgb * l.colour.w * l.colour.w * weight",
                )
            }
            Some(ClusterFault::NoFalloff) => {
                *text = text.replaced("window * window / max(d2, 0.0001)", "window * window")
            }
            Some(ClusterFault::NoCone) => {
                *text = text.replaced(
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
impl<M: crate::producer::models::Moving> Solids<M> {
    /// Enables local lights on socketed models before registration.
    /// Refuses a producer without sockets; call `socket_models`, then `socket_lamps`.
    pub fn socket_lamps(&mut self) {
        self.unregistered("socket_lamps", 0);
        assert!(
            self.sockets(),
            "A-socket-lamps-missing: call socket_models(...), then socket_lamps()"
        );
        const SOCKET_HOOKS: Hooks = Hooks {
            register: HOOKS.register,
            sync: HOOKS.sync,
            #[cfg(not(exact_baked_shaders))]
            text: HOOKS.text,
            report: HOOKS.report,
            forget: HOOKS.forget,
            frame: |_, _, _, _| debug_assert!(false, "A-socket-lamps-frame: use the socket frame"),
            socket_frame: Some(Lamps::frame_with::<true>),
        };
        self.lamps = Some((Lamps::default(), &SOCKET_HOOKS));
    }
}
macro_rules! lamps {
    ($mode:ty; $($generic:tt)*) => {
        impl $($generic)* Solids<$mode> {
            /// Enables local light looks and their per-view grid before registration.
            /// Refuses sockets; enable those lights with `socket_lamps()` instead.
            pub fn lamps(&mut self) {
                self.unregistered("lamps", 0);
                assert!(!self.sockets(), "A-socket-lamps: use socket_lamps()");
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
    };
}
lamps!((););
lamps!(M; <M: crate::producer::models::Moving>);
macro_rules! frame_light {
    ($light:expr) => {
        $light
    };
    ($light:expr, $socket:ident, $scope:expr, $owner:expr) => {{
        let mut light = $light;
        match $socket($scope, $owner) {
            Some(Some(matrix)) => {
                let position = matrix.point(exact_game_core::math::Vec3::ZERO);
                let direction =
                    (matrix.point(-exact_game_core::math::Vec3::Z) - position).normalize_or_zero();
                light.data[0..3].copy_from_slice(&[position.x, position.y, position.z]);
                light.data[8..11].copy_from_slice(&[direction.x, direction.y, direction.z]);
            }
            Some(None) => continue,
            None => {}
        }
        light
    }};
}
// The ordinary frame expands without a callback or a matrix path.
macro_rules! lamp_frame {
    ($name:ident $(<$enabled:ident>)? $(, $socket:ident)?) => {
        fn $name $(<const $enabled: bool>)?(
            &mut self,
            at: &FrameAt,
            out: &mut FrameData<'_>,
            shadows: Option<crate::Shadows>
            $(, $socket: &mut SocketPose<'_>)?
        ) {
            let splits = shadows.map_or([0.0; 4], |s| crate::cascade::splits(&at.camera, &s));
            let mut lights = Vec::with_capacity(self.live);
            for ((scope, owner, part), (lamp, cone, cache)) in self.rows.iter_mut().flatten() {
                if lamp.range == 0.0 || scope.is_some_and(|v| v != at.view) {
                    continue;
                }
                #[cfg(debug_assertions)]
                let again = self.seed == Some(ClusterFault::AdmitEveryFrame);
                #[cfg(not(debug_assertions))]
                let again = false;
                let pair = if again {
                    out.pair(*scope, owner, *part)
                } else {
                    out.retained_pair(*scope, owner, *part, cache)
                };
                if let Some((before, now)) = pair {
                    if before != now && at.phase < 1.0 {
                        out.moving();
                    }
                    let mut pose = before.lerp(now, at.phase);
                    #[cfg(debug_assertions)]
                    if self.seed == Some(ClusterFault::TickPose) {
                        pose = now;
                    }
                    let _ = &mut pose;
                    let mut light = frame_light!(Light::new(*lamp, *cone, pose) $(, $socket, *scope, owner)?);
                    if !self.shadow_tiles.is_empty() {
                        if let Ok(pos) = self.shadow_tiles.binary_search_by(|(k, _)| {
                            k.0.cmp(scope)
                                .then_with(|| k.1.cmp(owner))
                                .then_with(|| k.2.cmp(part))
                        }) {
                            let [base, count] = self.shadow_tiles[pos].1;
                            light.data[13] = base;
                            light.data[14] = count;
                        }
                    }
                    lights.push(light);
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
    };
}
impl Lamps {
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        let lamps = c
            .of::<Lamp>()
            .map(|(o, v)| (o, crate::producer::LAMP_PART, v.map(|v| (*v, [-1.0, -1.0]))));
        let spots = c.of::<Spot>().map(|(o, v)| {
            (
                o,
                crate::producer::SPOT_PART,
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
            let key = (out.view(), owner.clone(), part);
            match value {
                None => {
                    if let Ok(pos) = self.by_key.binary_search_by(|(k, _)| k.cmp(&key)) {
                        let (_, slot) = self.by_key.remove(pos);
                        self.rows[slot] = None;
                        self.live -= 1;
                        out.remove(owner, part);
                        if self.live == 0 {
                            self.rows.clear();
                        } else if self.rows.len() > 64 && self.live * 4 <= self.rows.len() {
                            let mut compacted = Vec::with_capacity(self.live);
                            for entry in self.rows.drain(..).flatten() {
                                if let Ok(p) =
                                    self.by_key.binary_search_by(|(k, _)| k.cmp(&entry.0))
                                {
                                    self.by_key[p].1 = compacted.len();
                                }
                                compacted.push(Some(entry));
                            }
                            self.rows = compacted;
                        }
                    }
                }
                Some((lamp, cone)) => {
                    match self.by_key.binary_search_by(|(k, _)| k.cmp(&key)) {
                        Ok(pos) => {
                            let slot = self.by_key[pos].1;
                            let row = &mut self.rows[slot].as_mut().expect("indexed lamp row").1;
                            (row.0, row.1) = (lamp, cone);
                        }
                        Err(pos) => {
                            let slot = self.rows.len();
                            self.by_key.insert(pos, (key.clone(), slot));
                            self.rows
                                .push(Some((key, (lamp, cone, FramePosePair::default()))));
                            self.live += 1;
                        }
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
    lamp_frame!(frame);
    lamp_frame!(frame_with<ENABLED>, socket);
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    fn assets() -> crate::ModelAssets {
        crate::ModelAssets::new(
            exact_game_asset::Shelf::default(),
            &exact_game_asset::catalogue::write(256, [0; 2], &[], &[]),
        )
        .unwrap()
    }

    #[test]
    fn lamps_before_sockets_are_refused() {
        let mut solids = Solids::new();
        solids.lamps();
        assert_eq!(
            solids.socket_models(assets(), 1, 1).err(),
            Some("A-socket-lamps-order: call socket_models(...), then socket_lamps()")
        );
    }

    #[test]
    fn ordinary_lamps_on_sockets_are_refused_before_installing_hooks() {
        let (mut solids, _) = Solids::new().socket_models(assets(), 1, 1).unwrap();
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solids.lamps()));
        assert!(solids.lamps.is_none());
        let refused = refused.expect_err("ordinary lamps must refuse sockets");
        let message = refused
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| refused.downcast_ref::<String>().map(String::as_str))
            .unwrap();
        assert_eq!(message, "A-socket-lamps: use socket_lamps()");
    }

    #[test]
    fn ordinary_lamps_install_only_the_ordinary_table() {
        assert!(HOOKS.socket_frame.is_none());
        let mut rigid = Solids::new();
        rigid.lamps();
        assert!(std::ptr::eq(rigid.lamps.unwrap().1, &HOOKS));
        for lamps_first in [false, true] {
            let mut solids = Solids::new();
            if lamps_first {
                solids.lamps();
            }
            let (mut solids, _) = solids.animated_models(assets(), 1, 1).unwrap();
            if !lamps_first {
                solids.lamps();
            }
            assert!(std::ptr::eq(solids.lamps.unwrap().1, &HOOKS));
        }
    }

    #[test]
    fn socket_lamps_require_sockets_before_installing_hooks() {
        let (mut solids, _) = Solids::new().animated_models(assets(), 1, 1).unwrap();
        let refused =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solids.socket_lamps()));
        assert!(solids.lamps.is_none());
        let refused = refused.expect_err("socket lamps must require sockets");
        let message = refused
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| refused.downcast_ref::<String>().map(String::as_str))
            .unwrap();
        assert_eq!(
            message,
            "A-socket-lamps-missing: call socket_models(...), then socket_lamps()"
        );
    }

    #[test]
    fn socket_lamps_install_only_the_socket_table() {
        let (mut solids, _) = Solids::new().socket_models(assets(), 1, 1).unwrap();
        assert!(solids.lamps.is_none());
        solids.socket_lamps();
        let hooks = solids.lamps.unwrap().1;
        assert!(hooks.socket_frame.is_some());
        assert!(!std::ptr::eq(hooks, &HOOKS));
        assert!(!std::ptr::fn_addr_eq(hooks.frame, HOOKS.frame));
    }
}
