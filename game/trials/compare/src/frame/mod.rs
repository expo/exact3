//! The frame comparison (LLP 1183 §8, "A second comparison"): what a drawn `cubes`
//! frame costs the CPU, exact3 against exact2, offscreen at 1280×720 on this
//! machine's adapter with no display. `../../frame` runs it.
//!
//! [`Drawn`] is the ported cubes scene with what a renderer reads: each cube's
//! [`Mesh`] look, an instanced unlit box of the mesh producer, tinted by the hue
//! exact2 colours it with, and the view's camera from the orbiting camera entity,
//! with exact2's 60° vertical field of view. exact2 lights its cubes (one sun, an
//! ambient environment, a tone pass); the standalone mesh trial draws its cubes
//! unlit. [`gpu`] draws it through `Renderer::advance`, `Renderer::frame` and the
//! native executor, and [`table`] reads both engines' readings.
//!
//! The three cells: every cube turning, the first one in a hundred turning, and
//! none turning (the camera orbits in each), as exact2's example's modes are.

mod clocks;
pub mod gpu;
mod lit;
mod paired;
pub mod table;

use crate::cubes::{Cubes, CubesArgs, Orbit, Spin};
use crate::geom::{at, looking_at};
use exact_game_core::math::{cos, sin, Pose, Vec3};
use exact_game_core::{
    Camera, Data, Game, Input, Lens, Present, Read, Registration, Settings, Transform, ViewTick,
    World,
};
use exact_game_mesh::{Mesh, Meshes, Model, ModelId, Part, Vertex};

/// Which cubes turn each tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Turning {
    /// Every cube: the ported tick itself.
    #[default]
    All,
    /// The first `n / 100` cubes, in entity order.
    OneInHundred,
    /// None: a still scene redrawn as the camera orbits.
    Still,
    /// Every spin changes and its look reads it.
    SpinReads,
}

impl Turning {
    /// The cell's name in readings and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Turning::All => "all",
            Turning::OneInHundred => "one-percent",
            Turning::Still => "still",
            Turning::SpinReads => "spin-reads",
        }
    }

    pub fn parse(s: &str) -> Turning {
        match s {
            "all" => Turning::All,
            "one-percent" => Turning::OneInHundred,
            "still" => Turning::Still,
            "spin-reads" => Turning::SpinReads,
            other => panic!("no cell `{other}`: all, one-percent or still"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct DrawnArgs {
    pub cubes: CubesArgs,
    pub turning: Turning,
}

/// exact2's cubes camera: 60° vertically, nothing nearer than a tenth of a unit.
pub fn lens() -> Lens {
    Lens::perspective(core::f32::consts::FRAC_PI_3, 0.1)
}

/// The one model every cube shows.
pub const CUBE: ModelId = ModelId(0);

/// The ported cubes, drawn.
pub type Drawn = DrawnCubes<false>;

/// A uniform white box and a wider orbit qualify the paired instrument.
pub struct DrawnCubes<const UNIFORM: bool, const LIT: bool = false>;

impl<const UNIFORM: bool, const LIT: bool> Game for DrawnCubes<UNIFORM, LIT> {
    type Args = DrawnArgs;

    fn registration() -> Registration {
        let base = Cubes::registration().list(exact_game_render_core::list());
        if LIT {
            base.list(exact_game_3d::list())
                .list(exact_game_post::tone_map_list())
        } else {
            base.list(exact_game_mesh::list())
        }
    }

    fn setup(w: &mut World, args: &DrawnArgs) {
        Cubes::setup(w, &args.cubes);
        if UNIFORM {
            w.query::<&mut Orbit>().for_each(|mut orbit| {
                orbit.radius *= paired::ORBIT_SCALE;
                orbit.height *= paired::ORBIT_SCALE;
            });
        }
    }

    fn tick(w: &mut World, input: &Input, args: &DrawnArgs) {
        let moving = match args.turning {
            Turning::All | Turning::SpinReads => return Cubes::tick(w, input, &args.cubes),
            Turning::OneInHundred => args.cubes.n as usize / 100,
            Turning::Still => 0,
        };
        let mut spins = w.query::<(&Spin, &mut Transform)>();
        for (_, (spin, mut t)) in spins.iter().take(moving) {
            t.0.rotation = (spin.step * t.0.rotation).normalize();
        }
        drop(spins);
        // The ported tick's orbit, for a scene radius that is never zero.
        let seconds = (w.tick().0 + 1) as f32 / 60.0;
        w.query::<(&Orbit, &mut Transform)>()
            .for_each(|(orbit, mut t)| {
                let angle = seconds * std::f32::consts::TAU / orbit.period;
                let (x, z) = (cos(angle) * orbit.radius, sin(angle) * orbit.radius);
                *t = Transform(looking_at(at(x, orbit.height, z), Vec3::ZERO, Vec3::Y));
            });
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        if LIT {
            lit::present(w, p);
            return;
        }
        p.each::<Spin>(w, |entity, _, out| {
            out.look(Mesh {
                model: CUBE,
                tint: if UNIFORM { [255; 4] } else { hue(entity.index) },
            });
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        w.query::<(&Orbit, &Transform)>()
            .for_each(|(_, t)| v.camera(Camera::new(t.0, lens())));
    }
}

/// The same scene with a look that reads the spin changed by each tick.
pub struct SpinReads<const QUANTIZED: bool = false>;
impl<const QUANTIZED: bool> Game for SpinReads<QUANTIZED> {
    type Args = DrawnArgs;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &DrawnArgs) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &DrawnArgs) {
        Drawn::tick(w, input, args);
        w.query::<&mut Spin>().for_each(|mut spin| {
            if QUANTIZED {
                spin.step =
                    exact_game_core::math::Quat::from_axis_angle(Vec3::Y, 0.0001) * spin.step;
            } else {
                spin.step.x = -spin.step.x;
                spin.step.y = -spin.step.y;
                spin.step.z = -spin.step.z;
                spin.step.w = -spin.step.w;
            }
        });
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Spin>(w, |entity, spin, out| {
            let mut tint = hue(entity.index);
            tint[0] = if QUANTIZED {
                (spin.step.y.abs().min(1.0) * 255.0) as u8
            } else {
                u8::from(spin.step.w.is_sign_negative()) * 255
            };
            out.look(Mesh { model: CUBE, tint });
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        Drawn::view(w, v);
    }
}

/// The colour exact2 gives cube `i`: a hue at `i · 0.61803`, saturated.
pub fn hue(i: u32) -> [u8; 4] {
    let x = (i as f64 * 0.61803).fract() as f32 * 6.0;
    let f = x - x as u32 as f32;
    let [r, g, b] = match x as u32 % 6 {
        0 => [1.0, f, 0.0],
        1 => [1.0 - f, 1.0, 0.0],
        2 => [0.0, 1.0, f],
        3 => [0.0, 1.0 - f, 1.0],
        4 => [f, 0.0, 1.0],
        _ => [1.0, 0.0, 1.0 - f],
    };
    let [r, g, b] = [r, g, b].map(|c: f32| (c * 255.0 + 0.5) as u8);
    [r, g, b, 255]
}

/// The mesh producer, given one box of `side` units centred on its owner: six
/// faces of four white vertices, one part.
pub fn cube(side: f32) -> Meshes {
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    // Each face's outward normal and two edges whose cross product is it.
    let faces = [
        (x, y, z),
        (-x, z, y),
        (y, z, x),
        (-y, x, z),
        (z, x, y),
        (-z, y, x),
    ];
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for (n, u, v) in faces {
        let base = vertices.len() as u32;
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            vertices.push(Vertex {
                position: (n + u * a + v * b) * (side * 0.5),
                colour: [255; 4],
            });
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|k| base + k));
    }
    let mut meshes = Meshes::new();
    meshes.model(Model {
        vertices,
        indices,
        parts: vec![Part {
            indices: 0..36,
            pose: Pose::IDENTITY,
            tint: [255; 4],
        }],
    });
    meshes
}
