//! A game's frames on both executors (LLP 1187 D3): each scene is stepped a fixed
//! number of ticks with no window and drawn offscreen through the reference from
//! the WGSL the engine assembles, and through the Metal executor from the keys of
//! the scene's own bundle, baked by `bake_game` from the requests its first frame
//! makes. The read-back pictures must agree byte for byte, the census's parity rule.
//! On a Mac the native executor is Metal; on Linux it is Vulkan, from a Vulkan bundle.
#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "frames/scenes.rs"]
mod scenes;
#[path = "frames/shipping.rs"]
mod shipping;

use exact_game_render_core::{Renderer, ShaderKeys};
use exact_gpu_bake::{GameShaderLedger, GameTarget, ShaderRequest, bake_game, shader_key};
use exact_gpu_device::{Capabilities, Command, Device, Frame, ReplyBody, ShaderKey, SubmissionId};
use exact_gpu_manifest::sha256;
use exact_gpu_wgpu::WgpuDevice;
use scenes::Scene;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The ticks each scene runs, and the ticks it is drawn at.
const TICKS: u64 = 30;
const DRAWN: [u64; 3] = [1, 15, 30];

/// What a session's first frame asks of the executor: each module's text and
/// vertex layouts, in creation order.
struct Requests {
    modules: Vec<(String, Vec<Vec<exact_gpu_device::VertexLayout>>)>,
}

fn requests(renderer: &Renderer, frame: &Frame) -> Requests {
    let text = |r: exact_gpu_device::ByteRange| {
        String::from_utf8(frame.bytes[r.offset as usize..][..r.length as usize].to_vec()).unwrap()
    };
    assert!(
        renderer.selections().iter().all(Option::is_some),
        "every repository producer records its selection"
    );
    let mut handles = BTreeMap::new();
    let mut modules = Vec::new();
    for c in &frame.commands {
        match c {
            Command::CreateShaderModule(h, code, _) => {
                handles.insert(h.index, modules.len());
                modules.push((text(*code), Vec::new()));
            }
            Command::CreateRenderPipeline(_, desc) => {
                let layouts: &mut Vec<_> = &mut modules[handles[&desc.shader.index]].1;
                if !layouts.contains(&desc.vertices) {
                    layouts.push(desc.vertices.clone());
                }
            }
            _ => (),
        }
    }
    Requests { modules }
}

/// The scene's bundle, as a game's build makes it: its table from selection to key,
/// from the renderer's registrations, then its Metal manifest, from `bake_game`.
fn bundle(renderer: &Renderer, requests: &Requests) -> Result<(ShaderKeys, Vec<u8>), String> {
    let table = renderer.shader_table(|text| shader_key(text).unwrap())?;
    let mut ledger_requests = Vec::new();
    for (text, layouts) in &requests.modules {
        for layout in layouts {
            ledger_requests.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices: layout,
            });
        }
    }
    let ledger: GameShaderLedger<'_> = [("scene", ledger_requests)].into();
    let manifest = bake_game(&ledger, "scene", &target())?;
    Ok((table, manifest))
}

/// Submits a frame and gathers what it reads back, in the order of their ids.
fn submit(device: &mut dyn Device, frame: &Frame, id: u64) -> Result<Vec<Vec<u8>>, String> {
    let reads = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::ReadTexture { .. }))
        .count();
    device.submit(SubmissionId(id), frame);
    let (start, mut got, mut committed) = (Instant::now(), Vec::new(), false);
    while got.len() < reads || (reads == 0 && !committed) {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { id, bytes, .. } => got.push((id, bytes)),
                ReplyBody::Committed => committed = true,
                ReplyBody::Refused(r) => {
                    return Err(format!("command {}: {}", r.command_index, r.reason));
                }
                ReplyBody::Fault { reason, .. } => return Err(reason),
                _ => (),
            }
        }
        if start.elapsed() > Duration::from_secs(30) {
            return Err("submission timed out".into());
        }
        std::thread::yield_now();
    }
    got.sort_by_key(|(id, _)| *id);
    Ok(got.into_iter().map(|(_, bytes)| bytes).collect())
}

/// The scene's pictures at each drawn tick, through one device, from text or
/// from keys.
fn pictures(
    scene: &Scene,
    device: &mut dyn Device,
    keys: Option<&ShaderKeys>,
) -> Result<(Vec<Vec<u8>>, Frame), String> {
    let (mut sim, mut view, mut renderer) = (scene.make)();
    if let Some(keys) = keys {
        renderer.install_shader_keys(keys.clone())?;
    }
    let (mut read, mut first) = (Vec::new(), None);
    for tick in 1..=TICKS {
        scenes::advance(&mut sim, &mut view, &mut renderer);
        if DRAWN.contains(&tick) {
            let frame = scenes::frame(&sim, &view, &mut renderer, first.is_none());
            read.extend(submit(device, &frame, tick)?);
            first.get_or_insert(frame);
        }
    }
    Ok((read, first.unwrap()))
}

fn keyed_modules(frame: &Frame) -> (usize, Vec<ShaderKey>) {
    let text = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::CreateShaderModule(..)))
        .count();
    let keys = frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CreateBakedShaderModule(_, key, _) => Some(*key),
            _ => None,
        })
        .collect();
    (text, keys)
}

#[cfg(target_os = "macos")]
fn target() -> GameTarget {
    use exact_gpu_manifest::{MetalMathMode, MetalTarget};
    GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast)
}

#[cfg(target_os = "linux")]
fn target() -> GameTarget {
    let validator = std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into());
    GameTarget::Vulkan(exact_gpu_bake::SpirvValidator::open(validator).unwrap())
}

/// The native executor, with the bundle's manifest registered. The renderer draws
/// from a record's first instance, which the reference grants.
#[cfg(target_os = "macos")]
fn native(manifest: &[u8]) -> Result<Box<dyn Device>, String> {
    let mut metal = exact_gpu_metal::MetalDevice::new(Capabilities::BASE_INSTANCE)?;
    metal.register_shaders(exact_gpu_manifest::decode_metal_manifest(manifest)?)?;
    Ok(Box::new(metal))
}

#[cfg(target_os = "linux")]
fn native(manifest: &[u8]) -> Result<Box<dyn Device>, String> {
    let mut vk = exact_gpu_vulkan::VulkanDevice::new(Capabilities::BASE_INSTANCE)?;
    let entries = exact_gpu_manifest::decode_vulkan_manifest(manifest)?;
    // SAFETY: each entry came from bake_game with the pinned validator, in this run.
    unsafe { vk.register_shaders(entries)? };
    Ok(Box::new(vk))
}

fn run(scene: &Scene) -> Result<(), String> {
    let mut reference = pollster::block_on(WgpuDevice::new(Default::default()))?;
    let (text_pictures, text_frame) = pictures(scene, &mut reference, None)?;
    let (_, _, renderer) = (scene.make)();
    let requests = requests(&renderer, &text_frame);
    let (keys, manifest) = bundle(&renderer, &requests)?;
    let mut native = native(&manifest)?;
    assert!(!native.compiles_source() && reference.compiles_source());
    let (keyed_pictures, keyed_frame) = pictures(scene, &mut *native, Some(&keys))?;
    let (sources, baked) = keyed_modules(&keyed_frame);
    let expected = requests
        .modules
        .iter()
        .map(|(text, _)| shader_key(text).unwrap())
        .collect::<Vec<_>>();
    let colours = text_pictures.iter().map(|p| {
        let set = p.chunks(4).collect::<std::collections::BTreeSet<_>>();
        set.len()
    });
    println!(
        "{}: distinct colours in each picture {:?}",
        scene.name,
        colours.collect::<Vec<_>>()
    );
    println!(
        "{}: {} modules ({} from keys, {} from text), {} library bytes, {} pictures of {} bytes",
        scene.name,
        requests.modules.len(),
        baked.len(),
        sources,
        manifest.len(),
        keyed_pictures.len(),
        keyed_pictures.first().map_or(0, Vec::len),
    );
    if sources != 0 || baked != expected {
        return Err(format!(
            "{}: the keyed frame sent {sources} texts and keys {:?} for {:?}",
            scene.name,
            baked.iter().map(|k| hex(&k.0[..4])).collect::<Vec<_>>(),
            expected.iter().map(|k| hex(&k.0[..4])).collect::<Vec<_>>(),
        ));
    }
    // Each claimed feature is in each picture on each executor: drawn without it
    // alone, every picture changes.
    for (feature, make) in &scene.features {
        let without = Scene {
            name: scene.name,
            make: *make,
            features: Vec::new(),
        };
        let mut fresh = pollster::block_on(WgpuDevice::new(Default::default()))?;
        let (lacking, _) = pictures(&without, &mut fresh, None)?;
        for (executor, drawn) in [("reference", &text_pictures), ("native", &keyed_pictures)] {
            shows(drawn, &lacking).map_err(|e| {
                format!(
                    "{}: the {executor} pictures do not show {feature}: {e}",
                    scene.name
                )
            })?;
        }
    }
    let differing = text_pictures
        .iter()
        .zip(&keyed_pictures)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (a, b))| {
            let pixels = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count();
            format!("picture {i}: {pixels} of {} pixels differ", a.len() / 4)
        })
        .collect::<Vec<_>>();
    let blank = text_pictures
        .iter()
        .filter(|p| p.chunks(4).all(|q| q == &p[..4]))
        .count();
    if !differing.is_empty() || blank == text_pictures.len() {
        return Err(format!(
            "{}: {} ({blank} of {} pictures one colour, the first {:?})",
            scene.name,
            differing.join("; "),
            text_pictures.len(),
            &text_pictures[0][..4]
        ));
    }
    Ok(())
}

/// The fewest pixels of a 64 by 64 picture a feature must change.
const SHOWN: usize = 8;

/// Whether every picture of `drawn` differs from the same picture of `lacking`, the
/// scene drawn without one feature, in `SHOWN` pixels or more.
fn shows(drawn: &[Vec<u8>], lacking: &[Vec<u8>]) -> Result<(), String> {
    if drawn.len() != lacking.len() || drawn.len() != DRAWN.len() {
        return Err(format!(
            "{} pictures against {}",
            drawn.len(),
            lacking.len()
        ));
    }
    let short = drawn
        .iter()
        .zip(lacking)
        .enumerate()
        .map(|(i, (a, b))| {
            (
                i,
                a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count(),
            )
        })
        .filter(|(_, n)| *n < SHOWN)
        .map(|(i, n)| format!("picture {i} changes in {n} pixels"))
        .collect::<Vec<_>>();
    short.is_empty().then_some(()).ok_or(short.join("; "))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
#[ignore = "bakes two scenes' native shaders and draws them on this machine's GPU"]
fn game_frames_on_both_executors() {
    let failures = [scenes::planar(), scenes::spatial()]
        .iter()
        .filter_map(|scene| run(scene).err())
        .collect::<Vec<_>>();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The seed: a claimed feature whose variant leaves it in changes no picture, and
/// the check refuses the scene.
#[test]
#[ignore = "bakes the planar scene's native shaders and draws it on this machine's GPU"]
fn seeded_a_feature_that_changes_no_picture_is_refused() {
    let refusal = run(&scenes::planar_claiming_nothing()).unwrap_err();
    println!("{refusal}");
    assert!(
        refusal.contains("do not show a feature left in: picture 0 changes in 0 pixels"),
        "{refusal}"
    );
}

/// A request outside the bundle is refused by name: the planar scene's bundle
/// without its sprite selection.
#[test]
#[ignore = "bakes the planar scene's native shaders"]
fn a_request_outside_the_bundle_is_refused_by_name() {
    let scene = scenes::planar();
    let mut reference = pollster::block_on(WgpuDevice::new(Default::default())).unwrap();
    let (_, frame) = pictures(&scene, &mut reference, None).unwrap();
    let (_, _, renderer) = (scene.make)();
    let (mut keys, manifest) = bundle(&renderer, &requests(&renderer, &frame)).unwrap();
    let sprites = keys
        .0
        .keys()
        .find(|s| s.name == "sprites")
        .expect("the planar scene draws sprites")
        .clone();
    keys.0.remove(&sprites);
    let mut native = native(&manifest).unwrap();
    let refusal = pictures(&scene, &mut *native, Some(&keys)).unwrap_err();
    println!("{refusal}");
    assert!(
        refusal.starts_with("sprites [") && refusal.contains("not in the game's shader bundle"),
        "{refusal}"
    );
}

#[test]
#[ignore = "qualifies geometry ID-pass, V5 rotations, ASTC 4x4 decode, and RenderScale::Medium on this machine's GPU"]
fn shipping_d6_frames_on_both_executors() {
    let target = target();
    shipping::qualify_id_pass_geometry(&target, submit).unwrap();
    shipping::qualify_v5_rotation_pixels(&target, submit).unwrap();
    shipping::qualify_astc_solid_decode(&target, submit).unwrap();
    shipping::qualify_scaled_render_view(submit).unwrap();
    #[cfg(target_os = "macos")]
    shipping::qualify_plant_life_packaged_shipping(submit).unwrap();
}

#[test]
#[ignore = "verifies W1 seeded D6 qualification refusals (swapped quadrant, channel order, corrupted scale)"]
fn seeded_shipping_d6_mutations_are_refused() {
    shipping::seeded_d6_qualification_refusals().unwrap();
}
