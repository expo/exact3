//! GPU-evaluated 3D particle producer ([`Particles3D`]) for linear HDR scenes.
//!
//! Each [`Emitter3D`] look writes one 160-byte payload once and evaluates all
//! particle motion, turbulence, velocity-aligned streaks, and colour/size ramps
//! on the GPU from the renderer's displayed tick — zero per-frame CPU stepping.

use exact_game_core::math::Vec3;
use exact_game_core::{components, Owner, Tick, ViewId};
use exact_game_render_core::{
    Batch, Blend, Changes, Draw, Pass, PassTarget, PayloadId, Pipeline, PipelineId, Producer,
    Records, Registrar, Reported, Role, ViewMath,
};

const PAYLOAD: usize = 160;
#[cfg(not(exact_baked_shaders))]
const WGSL: &str = crate::text::shader!("particles.wgsl");

/// Blending mode for a 3D particle emitter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticleBlend {
    #[default]
    Alpha,
    Additive,
}

/// Procedural billboard shape drawn for each particle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticleShape {
    #[default]
    SoftDisc = 0,
    Droplet = 1,
    Streak = 2,
    Sparkle = 3,
}

/// Volume within which particles spawn relative to the emitter origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SpawnShape {
    #[default]
    Point,
    Box(Vec3),
    Sphere(f32),
    Cone(f32),
}

/// One GPU-evaluated 3D particle burst or looping stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emitter3D {
    pub count: u32,
    pub start_tick: u64,
    pub seed: u32,
    pub tick_hz: f32,
    pub life: [f32; 2],
    pub spawn: SpawnShape,
    pub velocity: Vec3,
    pub velocity_spread: f32,
    pub accel: Vec3,
    pub drag: f32,
    pub turbulence: f32,
    pub colour_start: [f32; 4],
    pub colour_end: [f32; 4],
    pub size: [f32; 2],
    pub stretch: f32,
    pub shape: ParticleShape,
    pub blend: ParticleBlend,
    pub looping: bool,
    pub world_space: bool,
    pub fade_in: bool,
}

impl Emitter3D {
    pub fn burst(count: u32, start_tick: u64, seed: u32) -> Self {
        Self {
            count: count.clamp(1, 4096),
            start_tick,
            seed,
            tick_hz: 60.0,
            life: [0.4, 0.8],
            spawn: SpawnShape::Point,
            velocity: Vec3::new(0.0, 2.0, 0.0),
            velocity_spread: 1.2,
            accel: Vec3::new(0.0, -9.8, 0.0),
            drag: 0.5,
            turbulence: 0.0,
            colour_start: [4000.0, 4000.0, 4000.0, 1.0],
            colour_end: [4000.0, 4000.0, 4000.0, 0.0],
            size: [0.12, 0.04],
            stretch: 1.0,
            shape: ParticleShape::Droplet,
            blend: ParticleBlend::Alpha,
            looping: false,
            world_space: true,
            fade_in: false,
        }
    }

    pub fn stream(count: u32, seed: u32) -> Self {
        Self {
            looping: true,
            fade_in: true,
            world_space: false,
            ..Self::burst(count, 0, seed)
        }
    }

    pub fn life(mut self, min_s: f32, max_s: f32) -> Self {
        self.life = [min_s, max_s.max(min_s)];
        self
    }

    pub fn spawn(mut self, spawn: SpawnShape) -> Self {
        self.spawn = spawn;
        self
    }

    pub fn velocity(mut self, velocity: Vec3, spread: f32) -> Self {
        self.velocity = velocity;
        self.velocity_spread = spread;
        self
    }

    pub fn accel(mut self, accel: Vec3) -> Self {
        self.accel = accel;
        self
    }

    pub fn drag(mut self, drag: f32) -> Self {
        self.drag = drag;
        self
    }

    pub fn turbulence(mut self, turbulence: f32) -> Self {
        self.turbulence = turbulence;
        self
    }

    pub fn colour(mut self, start: [f32; 4], end: [f32; 4]) -> Self {
        self.colour_start = start;
        self.colour_end = end;
        self
    }

    pub fn size(mut self, start: f32, end: f32) -> Self {
        self.size = [start, end];
        self
    }

    pub fn stretch(mut self, stretch: f32) -> Self {
        self.stretch = stretch;
        self
    }

    pub fn shape(mut self, shape: ParticleShape) -> Self {
        self.shape = shape;
        self
    }

    pub fn blend(mut self, blend: ParticleBlend) -> Self {
        self.blend = blend;
        self
    }

    pub fn world_space(mut self, world_space: bool) -> Self {
        self.world_space = world_space;
        self
    }

    pub fn tick_hz(mut self, hz: f32) -> Self {
        self.tick_hz = hz.max(1.0);
        self
    }
}

components! {
    looks: [Emitter3D],
}
pub use self::list as particles_list;

/// Producer that draws [`Emitter3D`] looks in linear HDR views with depth testing.
#[derive(Default)]
pub struct Particles3D {
    pipelines: Option<[PipelineId; 3]>,
    dummy: Option<exact_game_render_core::GeometryId>,
    counts: [u32; 2],
    looping_count: u32,
    deadline: Option<Tick>,
    live: Vec<(Owner, PayloadId, usize, bool)>,
}

impl Particles3D {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Producer for Particles3D {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("particles3d");
        r.look::<Emitter3D>();
        r.displayed_tick();
        r.deadline();
        r.payload(PAYLOAD);
        r.shader_part(1, &[1]);
        #[cfg(not(exact_baked_shaders))]
        r.shader(WGSL);
        #[cfg(exact_baked_shaders)]
        r.shader("");
        self.dummy = Some(r.geometry(
            &[exact_game_render_core::VertexFormat::Float32],
            vec![0; 4],
            None,
        ));
        let alpha = r.pipeline(
            Pipeline::new(Role::Color, "p3d_vertex", &[])
                .procedural()
                .fragment("p3d_fragment")
                .blend(Blend::Alpha)
                .depth_write(false)
                .linear(),
        );
        let add = r.pipeline(
            Pipeline::new(Role::Color, "p3d_vertex", &[])
                .procedural()
                .fragment("p3d_fragment")
                .blend(Blend::Add)
                .depth_write(false)
                .linear(),
        );
        let base = r.pipeline(
            Pipeline::new(
                Role::Color,
                "p3d_vertex",
                &[exact_game_render_core::VertexFormat::Float32],
            )
            .fragment("p3d_fragment")
            .depth_write(false)
            .linear(),
        );
        self.pipelines = Some([alpha, add, base]);
    }

    fn until(&self, _view: ViewId) -> Option<Tick> {
        if self.looping_count > 0 {
            Some(Tick(u64::MAX))
        } else {
            self.deadline
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        for (owner, value) in changes.of::<Emitter3D>() {
            let existing = self.live.iter().position(|(o, ..)| o == owner);
            let Some(emitter) = value else {
                if let Some(at) = existing {
                    let (_, payload, blend, looping) = self.live.swap_remove(at);
                    self.counts[blend] -= 1;
                    if looping {
                        self.looping_count -= 1;
                    }
                    out.remove(owner, 0);
                    out.free_payload(payload);
                }
                continue;
            };
            let origin = changes.pose(owner).translation;
            let count = emitter.count.clamp(1, 4096);
            let bytes = encode(emitter, origin, count);
            let blend = usize::from(emitter.blend == ParticleBlend::Additive);
            let key = (blend as u64) << 60;
            if let Some(at) = existing {
                let (_, payload, old_blend, old_loop) = &mut self.live[at];
                if *old_blend != blend {
                    self.counts[*old_blend] -= 1;
                    self.counts[blend] += 1;
                    *old_blend = blend;
                }
                if *old_loop != emitter.looping {
                    if emitter.looping {
                        self.looping_count += 1;
                    } else {
                        self.looping_count -= 1;
                    }
                    *old_loop = emitter.looping;
                }
                out.update_payload(*payload, &bytes);
                out.set(owner, 0, Draw::new(key).payload(*payload).count(count));
            } else {
                let payload = out.payload(&bytes);
                self.counts[blend] += 1;
                if emitter.looping {
                    self.looping_count += 1;
                }
                self.live
                    .push((owner.clone(), payload, blend, emitter.looping));
                out.set(owner, 0, Draw::new(key).payload(payload).count(count));
            }
            if !emitter.looping {
                let dur = (emitter.life[1] * emitter.tick_hz).ceil() as u64 + 2;
                let end = Tick(emitter.start_tick.saturating_add(dur));
                self.deadline = Some(match self.deadline {
                    Some(cur) if cur.0 >= end.0 => cur,
                    _ => end,
                });
            }
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if role != Role::Color || !matches!(pass.target(), PassTarget::Linear(..)) {
            return;
        }
        let (Some(pipelines), Some(dummy)) = (self.pipelines, self.dummy) else {
            return;
        };
        for blend in 0..2 {
            if self.counts[blend] == 0 {
                continue;
            }
            let start = (blend as u64) << 60;
            let end = start + (1u64 << 60);
            pass.draw(
                Batch::new(pipelines[2], dummy)
                    .counted(pipelines[blend], 6)
                    .keys(start..end),
            );
        }
    }

    fn report(&self, _view: &ViewMath, _out: &mut Reported<'_>) {}
}

fn encode(e: &Emitter3D, origin: Vec3, count: u32) -> [u8; PAYLOAD] {
    let (ext, spawn_kind) = match e.spawn {
        SpawnShape::Point => (Vec3::ZERO, 0.0f32),
        SpawnShape::Box(v) => (v, 0.0),
        SpawnShape::Sphere(r) => (Vec3::splat(r), 1.0),
        SpawnShape::Cone(r) => (Vec3::new(r, 0.0, r), 2.0),
    };
    let flags =
        u32::from(e.looping) | (u32::from(e.world_space) << 1) | (u32::from(e.fade_in) << 2);
    let slots: [f32; 40] = [
        ext.x,
        ext.y,
        ext.z,
        spawn_kind,
        e.velocity.x,
        e.velocity.y,
        e.velocity.z,
        e.velocity_spread,
        e.accel.x,
        e.accel.y,
        e.accel.z,
        e.drag,
        e.colour_start[0],
        e.colour_start[1],
        e.colour_start[2],
        e.colour_start[3],
        e.colour_end[0],
        e.colour_end[1],
        e.colour_end[2],
        e.colour_end[3],
        e.size[0],
        e.size[1],
        e.stretch,
        e.turbulence,
        e.life[0],
        e.life[1],
        e.tick_hz,
        e.shape as u32 as f32,
        f32::from_bits(e.start_tick as u32),
        f32::from_bits((e.start_tick >> 32) as u32),
        count as f32,
        f32::from_bits(e.seed),
        flags as f32,
        origin.x,
        origin.y,
        origin.z,
        0.0,
        0.0,
        0.0,
        0.0,
    ];
    let mut out = [0u8; PAYLOAD];
    for (i, v) in slots.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}
