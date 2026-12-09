//! A game's shader bundle as its build makes it (gpu/census README, "A game's
//! shader bundle"): its table from selection to key, from a renderer of the
//! game's producers, then the native manifest `bake_game` writes for every module
//! and vertex layout a held run of the game requests.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#![allow(dead_code)]
use exact_game_core::Game;
use exact_game_native::{held, Command, Options, Renderer};
use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
use exact_gpu_device::{Capabilities, Command as Do, VertexLayout};
use exact_gpu_manifest::sha256;
#[cfg(target_os = "macos")]
use exact_gpu_manifest::{MetalMathMode, MetalTarget};
use std::collections::BTreeMap;
use std::path::Path;

/// Each module's text and the vertex layouts its pipelines take, in creation order.
type Requests = Vec<(String, Vec<Vec<VertexLayout>>)>;

/// What `ticks` held ticks of the game send a device that compiles source,
/// captured in a file of `scratch`.
fn requests<G: Game>(options: &Options<G>, ticks: u64, name: &str, scratch: &Path) -> Requests {
    let frames = scratch.join(format!(
        "exact-game-native-bundle-{}-{name}.frames",
        std::process::id()
    ));
    let command = Command {
        held: true,
        ticks,
        frames: Some(frames.clone()),
        ..Command::default()
    };
    let (mut world, drawn) = held::run(options, &command).expect("the held run");
    held::write(&command, &mut world, &drawn).expect("the frames written");
    let bytes = std::fs::read(&frames).expect("the frames");
    let _ = std::fs::remove_file(&frames);
    let (mut at, mut modules, mut handles): (usize, Requests, BTreeMap<u32, usize>) =
        (0, vec![], BTreeMap::new());
    while at < bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let frame = exact_gpu_device::decode(&bytes[at + 4..at + 4 + len]).expect("a frame");
        at += 4 + len;
        let text = |r: exact_gpu_device::ByteRange| {
            String::from_utf8(frame.bytes[r.offset as usize..][..r.length as usize].to_vec())
                .unwrap()
        };
        for c in &frame.commands {
            match c {
                Do::CreateShaderModule(h, code, _) => {
                    let text = text(*code);
                    let index = match modules.iter().position(|(t, _)| *t == text) {
                        Some(index) => index,
                        None => {
                            modules.push((text, vec![]));
                            modules.len() - 1
                        }
                    };
                    handles.insert(h.index, index);
                }
                Do::CreateRenderPipeline(_, desc) => {
                    let layouts = &mut modules[handles[&desc.shader.index]].1;
                    if !layouts.contains(&desc.vertices) {
                        layouts.push(desc.vertices.clone());
                    }
                }
                _ => {}
            }
        }
    }
    modules
}

/// The bundle of game `G`, whose start adds `producers`, from `ticks` held ticks.
pub fn bundle<G: Game>(
    options: &Options<G>,
    producers: impl Fn(&mut Renderer),
    ticks: u64,
    name: &str,
) -> Vec<u8> {
    bundle_in(&std::env::temp_dir(), options, producers, ticks, name)
}

/// The bundle as `bundle` makes it, its frames captured in `scratch`: a
/// directory of the caller's own, where two callers of one process bake a game
/// of one name at once.
pub fn bundle_in<G: Game>(
    scratch: &Path,
    options: &Options<G>,
    producers: impl Fn(&mut Renderer),
    ticks: u64,
    name: &str,
) -> Vec<u8> {
    let mut renderer = Renderer::new(Capabilities::default(), 1, 0);
    renderer.record_selections().expect("selections recorded");
    producers(&mut renderer);
    let table = renderer
        .shader_table(|text| shader_key(text).expect("a key"))
        .expect("the game's table");
    let modules = requests(options, ticks, name, scratch);
    let mut ledger = vec![];
    for (text, layouts) in &modules {
        for layout in layouts {
            ledger.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices: layout,
            });
        }
    }
    let ledger: GameShaderLedger<'_> = [(name, ledger)].into();
    #[cfg(target_os = "linux")]
    let target = GameTarget::Vulkan(
        exact_gpu_bake::SpirvValidator::open(
            std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()),
        )
        .expect("the pinned validator"),
    );
    #[cfg(target_os = "macos")]
    let target = GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast);
    let manifest = bake_game(&ledger, name, &target).expect("the game's baked shaders");
    [table.encode(), manifest].concat()
}

/// Writes `bundle` as `<game>.shaders` beside the examples, where they read it,
/// through a sibling renamed over it.
pub fn beside_examples(game: &str, bundle: &[u8]) {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let profile =
        if dir.ends_with("out") && dir.ancestors().nth(3).is_some_and(|p| p.ends_with("build")) {
            dir.ancestors().nth(4).unwrap()
        } else {
            dir.parent().unwrap()
        };
    let examples = profile.join("examples");
    let path = examples.join(format!("{game}.shaders"));
    let part = examples.join(format!("{game}.shaders.{}", std::process::id()));
    std::fs::write(&part, bundle).unwrap();
    std::fs::rename(&part, &path).unwrap();
}
