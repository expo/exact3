//! The exact2 side of the frame comparison: exact2's `cubes` bench scene (scene 0)
//! drawn by exact2's own renderer to an offscreen target of 1280×720, as
//! `game/render/examples/cubes.rs` draws it: a `Feed` fed after the tick inside
//! `Sim::advance_with`, then `Feed::frame` and `Renderer::draw`, then a wait for
//! the GPU that no timing includes. `../frame` builds this against an exact2
//! checkout by path.
//!
//! One invocation reads one cell and prints `name value…` lines:
//!
//! - `frame <n> <all|one-percent|still>`: for each of the measured frames,
//!   `tick` (from the call to `Sim::advance_with` to its callback: input, the
//!   game's tick, the engine's steps after it and `present`), `feed` (the feed
//!   inside the callback: extraction, page hashes, uploads into the queue's
//!   staging memory), `after` (the rest of the advance), `encode` (`Feed::frame`
//!   and `Renderer::draw`: frame inputs, culling setup, command encoding and the
//!   queue's submission), `whole` (their sum), `bytes` (the transform pages the
//!   tick wrote, at 40 bytes a slot, which is what the feed uploads in these
//!   steady cells; per-frame uniforms are not counted), `draws` (the
//!   renderer's own count) and `cpu` (this thread's CPU time over the same
//!   phases, which time blocked does not advance).
//! - `coverage <n> <file> [<width> <height>]`: after 600 ticks, the frame at the
//!   last tick's poses, drawn at one sample a pixel (1280×720 unless given), its
//!   RGBA bytes written to `file`.
//!
//! `one-percent` turns the first n/100 cubes and `still` none, as the example's
//! modes do; the camera orbits in every cell.

mod paired_draw;

use cubes_logic::{Cubes, CubesArgs, Orbit, Spin};
use exact_game::{
    math, Actions, Clock, Game, Input, Present, Resource, SceneSamples, Sim, Transform, Value,
    Vec3, World, PAGE,
};
use exact_game_render::{Feed, FrameRenderer};
use exact_gpu::{fixture, wgpu};
use std::collections::BTreeMap;
use std::time::Instant;

const TICK: f64 = 1000.0 / 60.0;
const WARM: usize = 100;
const MEASURED: usize = 300;
const SIZE: (u32, u32) = (1280, 720);

/// How many cubes turn, as the example's `Still` resource says. Absent: all.
#[derive(Default, Resource)]
struct Still {
    moving: u64,
}

/// The bench's cubes, with the example's partial modes: with a `Still` resource
/// the tick turns its first `moving` cubes and orbits the camera as the bench's
/// tick does; without one it is the bench's own tick.
struct Turning;

impl Game for Turning {
    const ID: &'static str = Cubes::ID;
    const HZ: u32 = Cubes::HZ;
    type Args = CubesArgs;
    fn actions() -> Actions {
        Cubes::actions()
    }
    fn register(w: &mut World, args: &BTreeMap<&str, Value>) {
        Cubes::register(w, args)
    }
    fn setup(w: &mut World, args: &CubesArgs) {
        Cubes::setup(w, args)
    }
    fn paused(args: &CubesArgs) -> bool {
        Cubes::paused(args)
    }
    fn tick(w: &mut World, input: &Input, args: &CubesArgs) {
        let Some(moving) = w.try_resource::<Still>().map(|s| s.moving as usize) else {
            return Cubes::tick(w, input, args);
        };
        for (_, (spin, t)) in w.query::<(&Spin, &mut Transform)>().iter().take(moving) {
            t.rotation = (spin.step * t.rotation).normalize();
        }
        let seconds = (w.tick() + 1) as f32 / 60.0;
        for (_, (orbit, t)) in w.query::<(&Orbit, &mut Transform)>().iter() {
            let angle = seconds * std::f32::consts::TAU / orbit.period;
            *t = Transform::at(
                math::cos(angle) * orbit.radius,
                orbit.height,
                math::sin(angle) * orbit.radius,
            )
            .looking_at(Vec3::ZERO, Vec3::Y);
        }
    }
    fn present(p: &mut Present<'_>, args: &CubesArgs) {
        Cubes::present(p, args)
    }
}

#[path = "../src/frame/clocks.rs"]
mod clocks;
use clocks::cpu;

fn line(name: &str, values: impl IntoIterator<Item = impl std::fmt::Display>) {
    let values: Vec<String> = values.into_iter().map(|v| v.to_string()).collect();
    println!("{name} {}", values.join(" "));
}

/// A scene, its renderer and its target on this machine's adapter.
struct Scene<const ASSETS: bool = true> {
    gpu: exact_gpu::Gpu,
    sim: Sim<Turning>,
    feed: Feed,
    renderer: FrameRenderer<ASSETS>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    now: f64,
    /// Each transform page's generation when the last frame was read.
    generations: Vec<u64>,
}

impl<const ASSETS: bool> Scene<ASSETS> {
    fn new(n: u32, moving: Option<u64>, samples: SceneSamples, size: (u32, u32)) -> Self {
        let gpu = fixture::device().expect("this machine has an adapter");
        eprintln!("adapter: {:?}", gpu.adapter.get_info());
        let mut sim = Sim::<Turning>::new(CubesArgs { n, scene: 0 }).expect("the game starts");
        if let Some(moving) = moving {
            sim.world_mut().insert_resource(Still { moving });
        }
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = FrameRenderer::with_samples(&gpu.device, &gpu.queue, format, samples);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cubes"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut scene = Scene {
            gpu,
            sim,
            feed: Feed::default(),
            renderer,
            texture,
            view,
            size,
            now: 0.0,
            generations: Vec::new(),
        };
        scene
            .feed
            .feed(scene.sim.world(), &mut scene.renderer)
            .expect("the first feed");
        scene.sim.advance(0.0, Clock::Live);
        scene
    }

    /// One frame: one tick on the live clock with the feed after it, then the
    /// frame drawn and submitted, then a wait for the GPU outside every timing.
    /// Its readings in nanoseconds: tick, feed, the rest of the advance, encode,
    /// and the thread's CPU time over them; and the renderer's draws.
    fn frame(&mut self, alpha: Option<f32>) -> ([u64; 5], u32) {
        self.now += TICK;
        let (feed, renderer) = (&mut self.feed, &mut self.renderer);
        let cpu_before = cpu();
        let start = Instant::now();
        let (mut tick, mut fed) = (0, 0);
        let ran = self.sim.advance_with(self.now, Clock::Live, |w, left| {
            tick = start.elapsed().as_nanos() as u64;
            if left < 2 {
                let start = Instant::now();
                feed.feed(w, renderer).expect("the feed");
                fed = start.elapsed().as_nanos() as u64;
            }
        });
        let advanced = start.elapsed().as_nanos() as u64;
        assert_eq!(ran, 1, "a live advance by one period runs one tick");
        let start = Instant::now();
        let alpha = alpha.unwrap_or_else(|| self.sim.alpha());
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        let input = feed.frame(self.sim.world(), alpha, aspect);
        let stats = renderer.draw(&self.view, self.size, &input);
        let encode = start.elapsed().as_nanos() as u64;
        let cpu = cpu() - cpu_before;
        self.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        ([tick, fed, advanced - tick - fed, encode, cpu], stats.draws)
    }

    /// The bytes of the transform pages whose generation advanced since the last
    /// call: the feed writes each such page whole, 40 bytes a slot, into the
    /// current pose buffer.
    fn pages_written(&mut self) -> u64 {
        let limit = self.renderer.max_slots();
        let pages = self.sim.world().pages::<Transform>();
        let mut bytes = 0;
        for page in pages.iter() {
            let index = page.first as usize / PAGE;
            if self.generations.len() <= index {
                self.generations.resize(index + 1, u64::MAX);
            }
            if std::mem::replace(&mut self.generations[index], page.generation) != page.generation {
                bytes += (limit.saturating_sub(page.first) as u64).min(PAGE as u64) * 40;
            }
        }
        bytes
    }
}

fn moving(n: u32, cell: &str) -> Option<u64> {
    match cell {
        "all" => None,
        "one-percent" => Some(u64::from(n / 100)),
        "still" => Some(0),
        other => panic!("no cell `{other}`: all, one-percent or still"),
    }
}

/// One cell: the readings of each measured frame after the warm-up.
fn frames(n: u32, cell: &str) {
    let mut scene = Scene::<true>::new(n, moving(n, cell), SceneSamples::Four, SIZE);
    let mut rows = Vec::new();
    for i in 0..WARM + MEASURED {
        let (times, draws) = scene.frame(None);
        let bytes = scene.pages_written();
        if i >= WARM {
            rows.push((times, bytes, draws));
        }
    }
    let each = |k: usize| rows.iter().map(move |r| r.0[k]);
    line("tick", each(0));
    line("feed", each(1));
    line("after", each(2));
    line("encode", each(3));
    line("whole", rows.iter().map(|r| r.0[..4].iter().sum::<u64>()));
    line("cpu", each(4));
    line("bytes", rows.iter().map(|r| r.1));
    line("draws", rows.iter().map(|r| r.2));
    line("entities", [scene.sim.world().len()]);
}

/// The frame after 600 ticks at the last tick's poses, at one sample a pixel so
/// a pixel is covered when its centre is, written to `file` as RGBA bytes.
fn coverage(n: u32, file: &str, size: (u32, u32)) {
    let mut scene = Scene::<true>::new(n, None, SceneSamples::One, size);
    for _ in 0..600 {
        scene.frame(Some(1.0));
    }
    assert_eq!(scene.sim.world().tick(), 600, "600 ticks");
    let pixels = fixture::read(&scene.gpu, &scene.texture).expect("the frame reads back");
    assert_eq!((pixels.width, pixels.height), size);
    std::fs::write(file, &pixels.data).expect("the picture is written");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| -> u32 { args[i].parse().expect("a count") };
    match args.first().map(String::as_str) {
        Some(verb @ ("draw-probe" | "draw-samples" | "draw-split")) => {
            if let Err(error) = paired_draw::cell(number(1), &args[2], verb) {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        Some("frame") => frames(number(1), &args[2]),
        Some("coverage") => {
            let size = match args.len() {
                5 => (number(3), number(4)),
                _ => SIZE,
            };
            coverage(number(1), &args[2], size)
        }
        _ => panic!(
            "usage: frame <n> <all|one-percent|still> | coverage <n> <file> [<width> <height>]"
        ),
    }
}
