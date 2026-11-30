//! The frame comparison's cells on the Metal executor (LLP 1187 D1) beside the
//! reference: the same scene, renderer and frames, with each module named by its
//! key and its libraries baked when a scene is made, before anything is timed.
//! The two executors' pictures are the same bytes, and the nine cells' readings
//! are printed side by side:
//! `cargo test --release -p exact-game-compare --test frame_metal -- --ignored --nocapture`.
#![cfg(target_os = "macos")]

use exact_game_compare::cubes::{CubesArgs, Seeded};
use exact_game_compare::frame::gpu::{self, Reading, Scene, SIDE, SIZE, SURFACE};
use exact_game_compare::frame::{cube, DrawnArgs, Turning};
use exact_game_core::{Settings, Size, View, ViewId};
use exact_game_render_core::Renderer;
use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
use exact_gpu_device::{Capabilities, Command, Handle, PresentTarget, VertexLayout};
use exact_gpu_manifest::{decode_metal_manifest, sha256, MetalMathMode, MetalTarget};
use exact_gpu_metal::MetalDevice;

/// The scene's renderer, recording the selection its producer registers.
fn renderer(generation: u32) -> Result<Renderer, String> {
    let mut renderer = Renderer::new(Capabilities::default(), generation, 1);
    renderer.record_selections()?;
    renderer.add(cube(SIDE));
    Ok(renderer)
}

/// Each module's text and the vertex layouts its pipelines take.
type Modules = Vec<(String, Vec<Vec<VertexLayout>>)>;

/// The scene's modules, from its first frame as a device that compiles source
/// is sent it, and the renderer that made it.
fn requests(args: DrawnArgs) -> Result<(Renderer, Modules), String> {
    let mut renderer = renderer(1)?;
    let mut sim = gpu::sim(args)?;
    let size = Size {
        width: SIZE[0] as f32,
        height: SIZE[1] as f32,
    };
    let mut view = View::new(ViewId(0), size, 1.0);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let target = PresentTarget::Surface {
        surface: SURFACE,
        texture: Handle::new(0, 1),
    };
    let frame = renderer.frame(&sim, &view, 1.0, target);
    let (mut modules, mut handles) = (vec![], std::collections::BTreeMap::new());
    for command in &frame.commands {
        match command {
            Command::CreateShaderModule(handle, code, _) => {
                let text = &frame.bytes[code.offset as usize..][..code.length as usize];
                let text = String::from_utf8(text.to_vec()).map_err(|e| e.to_string())?;
                handles.insert(handle.index, modules.len());
                modules.push((text, vec![]));
            }
            Command::CreateRenderPipeline(_, desc) => {
                let layouts: &mut Vec<_> = &mut modules[handles[&desc.shader.index]].1;
                if !layouts.contains(&desc.vertices) {
                    layouts.push(desc.vertices.clone());
                }
            }
            _ => {}
        }
    }
    Ok((renderer, modules))
}

/// The scene of `args` on the Metal executor, from its shaders baked here.
fn scene(args: DrawnArgs) -> Result<Scene<MetalDevice>, String> {
    let (plain, modules) = requests(args)?;
    let table = plain.shader_table(|text| shader_key(text).expect("a key"))?;
    let mut ledger = vec![];
    for (text, layouts) in &modules {
        for vertices in layouts {
            ledger.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices,
            });
        }
    }
    let ledger: GameShaderLedger<'_> = [("cubes", ledger)].into();
    let target = GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast);
    let manifest = bake_game(&ledger, "cubes", &target)?;
    // The renderer draws from a record's first instance.
    let mut device = MetalDevice::new(Capabilities::BASE_INSTANCE)?;
    device.register_shaders(decode_metal_manifest(&manifest)?)?;
    device.attach_surface(SURFACE);
    eprintln!("adapter: Metal {}", device.name());
    let mut keyed = renderer(exact_gpu_device::Device::generation(&device))?;
    keyed.install_shader_keys(table)?;
    Scene::on(device, keyed, args, SIZE)
}

fn args(n: u32, turning: Turning) -> DrawnArgs {
    let cubes = CubesArgs {
        n,
        seeded: Seeded::None,
    };
    DrawnArgs { cubes, turning }
}

/// The cells on the Metal executor draw what they draw on the reference: after
/// three frames of each cell at 8,000 cubes, the two pictures are the same
/// bytes, and neither is one colour.
#[test]
#[ignore = "bakes the scene's Metal shaders with xcrun metal"]
fn the_cells_on_metal_draw_the_references_picture() {
    for turning in [Turning::All, Turning::OneInHundred, Turning::Still] {
        let mut reference = Scene::new(args(8000, turning), SIDE, SIZE).unwrap();
        let mut metal = scene(args(8000, turning)).unwrap();
        for _ in 0..3 {
            reference.frame().unwrap();
            metal.frame().unwrap();
        }
        let (ours, theirs) = (metal.picture().unwrap(), reference.picture().unwrap());
        let pairs = ours.chunks(4).zip(theirs.chunks(4));
        let differing = pairs.filter(|(a, b)| a != b).count();
        assert!(
            ours.len() == theirs.len() && differing == 0,
            "{}: {differing} pixels differ",
            turning.name()
        );
        assert!(
            ours.chunks(4).any(|pixel| pixel != &ours[..4]),
            "{}: the picture is one colour",
            turning.name()
        );
    }
}

/// The frames warmed and the frames read in a run of a cell, as the trial's.
const WARM: usize = 100;
const MEASURED: usize = 300;
/// The runs of a cell on each executor, taken in turn; a cell's reading is the
/// least of its runs' medians.
const RUNS: usize = 9;

/// The medians, in microseconds, of a run's frames: the whole frame (advance,
/// frame and submission), the submission alone, and this thread's CPU.
fn run<D: exact_gpu_device::Device>(mut scene: Scene<D>) -> [f64; 3] {
    for _ in 0..WARM {
        scene.frame().unwrap();
    }
    let frames: Vec<Reading> = (0..MEASURED).map(|_| scene.frame().unwrap()).collect();
    let median = |of: fn(&Reading) -> u64| {
        let mut all: Vec<u64> = frames.iter().map(of).collect();
        all.sort_unstable();
        all[all.len() / 2] as f64 / 1e3
    };
    [
        median(|r| r.advance + r.frame + r.submit),
        median(|r| r.submit),
        median(|r| r.cpu),
    ]
}

/// The nine cells on both executors, each run of the reference followed by one
/// on Metal: what a frame costs the CPU on each. A measurement, with no bar.
#[test]
#[ignore = "a measurement: bakes the scene's Metal shaders and draws 72,000 frames"]
fn the_nine_cells_on_both_executors() {
    println!("cubes cell | whole frame, us: wgpu, Metal, Metal/wgpu | submission, us: wgpu, Metal | thread CPU, us: wgpu, Metal");
    for n in [8_000, 64_000, 128_000] {
        for turning in [Turning::All, Turning::OneInHundred, Turning::Still] {
            let (mut wgpu, mut metal) = ([f64::MAX; 3], [f64::MAX; 3]);
            for _ in 0..RUNS {
                let reference = run(Scene::new(args(n, turning), SIDE, SIZE).unwrap());
                let keyed = run(scene(args(n, turning)).unwrap());
                for part in 0..3 {
                    wgpu[part] = wgpu[part].min(reference[part]);
                    metal[part] = metal[part].min(keyed[part]);
                }
            }
            println!(
                "{n:>6} {:<11} | {:8.1} {:8.1} {:5.2} | {:8.1} {:8.1} | {:8.1} {:8.1}",
                turning.name(),
                wgpu[0],
                metal[0],
                metal[0] / wgpu[0],
                wgpu[1],
                metal[1],
                wgpu[2],
                metal[2]
            );
        }
    }
}
