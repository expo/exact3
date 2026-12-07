//! A game's Vulkan bundle, baked from the modules its own first frames
//! request (LLP 1183.014 N11): the bake the hosted harness registers and the
//! one `examples/bake_shaders.rs` writes for the game package, so the package
//! carries the bundle the build machine's checks ran.

use exact_android_shell::{Insets, RawViewFacts};
use exact_game_android::Registered;
use exact_game_host::{Format, Frame, FrameClock, HostTime, Made, WallTime};
use exact_game_render_core::{Renderer, ShaderKeys};
use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
use exact_gpu_device::{Capabilities, Command, VertexLayout};
use std::collections::BTreeMap;

pub const PERIOD: u64 = 16_666_667;
/// A game under test: its registration and the table its renderer's
/// selections make.
pub struct Game {
    pub registered: Registered,
    pub table: fn() -> ShaderKeys,
}

fn table(renderer: &mut Renderer, producers: fn(&mut Renderer)) -> ShaderKeys {
    renderer.record_selections().unwrap();
    producers(renderer);
    renderer
        .shader_table(|text| shader_key(text).expect("a key"))
        .expect("the game's table")
}

pub fn drift() -> Game {
    Game {
        registered: Registered {
            name: "drift",
            hosted: exact_game_drift::hosted_from_args,
        },
        table: || {
            let mut renderer = Renderer::new(Capabilities::default(), 1, 0);
            table(&mut renderer, exact_game_drift::interactive::producers)
        },
    }
}

pub fn greybox() -> Game {
    Game {
        registered: Registered {
            name: "greybox",
            hosted: exact_game_greybox::hosted_from_args,
        },
        table: || {
            let mut renderer = Renderer::for_post(Capabilities::default(), 1, 0);
            table(&mut renderer, exact_game_greybox::host::producers)
        },
    }
}

/// A view of these pixels at density 1.
pub fn raw(width_px: u32, height_px: u32) -> RawViewFacts {
    RawViewFacts {
        width_px,
        height_px,
        density: 1.0,
        status: Insets([0; 4]),
        navigation: Insets([0; 4]),
        caption: Insets([0; 4]),
        cutout: Insets([0; 4]),
    }
}

/// The view every run opens: half Drift's window, whose movers it shows.
pub const WIDTH: u32 = 272;
pub const HEIGHT: u32 = 272;

/// The game's bundle: its table, then the Vulkan manifest baked from every
/// module and vertex layout its first frames request of a device that
/// compiles source.
pub fn bundle(game: &Game) -> Vec<u8> {
    let made = (game.registered.hosted)("{}", None)
        .unwrap()
        .into_made(None, WallTime(0))
        .unwrap();
    let Made::Ready { mut world, .. } = made else {
        panic!("a fresh world set a save aside");
    };
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world
        .view(exact_game_android::host_facts(
            raw(WIDTH, HEIGHT).derive().unwrap(),
        ))
        .unwrap();
    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = vec![];
    let mut handles = BTreeMap::new();
    for index in 0..8 {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let clock = FrameClock {
            began: HostTime(index * PERIOD),
            target: HostTime((index + 1) * PERIOD),
            period: PERIOD,
        };
        world.frame(clock, &mut frame).unwrap();
        for command in &frame.commands {
            match command {
                Command::CreateShaderModule(handle, code, _) => {
                    let range = &frame.bytes[code.offset as usize..][..code.length as usize];
                    let text = String::from_utf8(range.to_vec()).unwrap();
                    let index = match modules.iter().position(|(t, _)| *t == text) {
                        Some(index) => index,
                        None => {
                            modules.push((text, vec![]));
                            modules.len() - 1
                        }
                    };
                    handles.insert(handle.index, index);
                }
                Command::CreateRenderPipeline(_, desc) => {
                    let layouts = &mut modules[handles[&desc.shader.index]].1;
                    if !layouts.contains(&desc.vertices) {
                        layouts.push(desc.vertices.clone());
                    }
                }
                _ => {}
            }
        }
    }
    assert!(!modules.is_empty(), "the game requested no module");
    let mut requests = vec![];
    for (text, layouts) in &modules {
        for layout in layouts {
            requests.push(ShaderRequest {
                source_sha256: exact_gpu_manifest::sha256(text.as_bytes()),
                wgsl: text,
                vertices: layout,
            });
        }
    }
    let name = game.registered.name;
    let ledger: GameShaderLedger<'_> = [(name, requests)].into();
    let validator = exact_gpu_bake::SpirvValidator::open(
        std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()),
    )
    .expect("the pinned validator; fix: run under gpu/scripts/vulkan-environment.mjs");
    let manifest = bake_game(&ledger, name, &GameTarget::Vulkan(validator)).unwrap();
    [(game.table)().encode(), manifest].concat()
}
