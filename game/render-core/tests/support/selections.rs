//! Shared deterministic production registration list across all nine game render
//! and environment crates (`LLP 1233.000` D1.4 & D1.6).
//!
//! Included by both `game/tools/gpu-census/tests/selection_parity.rs` (normal build)
//! and the linked no-`wgpu` release probe binary in `game/render-core/tests/baked_warnings.rs`
//! (`--release --cfg exact_baked_shaders`) so both modes assert bit-for-bit identical
//! `Selection { name, words }` tables against `game/render-core/tests/golden_selections.txt`.
//! Excludes `debug_assertions`-only dev seeds/faults so dev and release builds match.

use exact_game_2d::{Atlas, Glyph, GlyphSet, GlyphSetId, PixelArt, Sprites};
use exact_game_3d::{
    EnvironmentMap, LocalShadows, ModelAssets, Particles3D, ShadowQuality, Shadows, Shape, Solids,
};
use exact_game_asset::{Cells, Entry, Kind, Place, Sampling, Shelf, catalogue};
use exact_game_core::ViewId;
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_foliage::FoliageFieldProducer;
use exact_game_fx::{Effect, Named};
use exact_game_id_pass::{
    IdDrawItem, IdScene, IdVertex, build_geometry_id_frame_with_shader, geometry_id_selection,
};
use exact_game_mesh::{Meshes, Model as MeshModel, Part as MeshPart, Vertex as MeshVertex};
use exact_game_post::{AmbientOcclusion, Bloom, post};
use exact_game_render_core::{Filter, Renderer, Selection};
use exact_game_sky::{VolumetricSky, VolumetricVortex};
use exact_game_terrain::{ProceduralTerrain, RoadProfile};
use exact_gpu_device::{Capabilities, ShaderKey};

fn sample_glyphs(id: u16) -> GlyphSet {
    let glyph = |c, x| Glyph::new(c, [x, 0, 3, 7], 4.0, Vec2::ZERO);
    GlyphSet::new(
        GlyphSetId::new(id),
        [8, 7],
        vec![255; 8 * 7 * 4],
        8.0,
        7.0,
        '?',
        vec![glyph('?', 0), glyph('A', 3)],
    )
}

fn sample_env_map() -> EnvironmentMap {
    let width = 32u32;
    let height = 24u32;
    EnvironmentMap {
        irradiance_sh: [[1.0, 1.0, 1.0]; 9],
        max_range: 10.0,
        width,
        height,
        yaw: 0.0,
        rgba: vec![128; (width * height * 4) as usize],
    }
}

fn arm_model_assets(arm_hex: &str) -> ModelAssets {
    let bytes = arm_hex
        .split_whitespace()
        .flat_map(|l| (0..l.len()).step_by(2).map(move |i| &l[i..i + 2]))
        .map(|h| u8::from_str_radix(h, 16).expect("hex byte"))
        .collect::<Vec<_>>();
    let geometry = match bytes[5] {
        2 => &bytes[40..40 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize],
        _ => &bytes[..],
    };
    let n = exact_game_asset::model::ModelRecord::read(geometry)
        .expect("arm ModelRecord")
        .counts();
    let mut h = exact_game_core::data::Hasher::new();
    h.bytes(&bytes);
    let entry = Entry {
        handle: 1,
        digest: h.finish(),
        group: exact_game_asset::START,
        bytes: bytes.len() as u32,
        kind: Kind::Model,
        place: Place::Unplaced,
        sampling: Sampling::Nearest,
        border: 0,
        layer: 0,
        origin: [0; 2],
        size: [n[0], n[1]],
        cells: Cells::Grid([n[2], n[3]]),
        keepers: 0,
    };
    let cat = catalogue::write(256, [0; 2], &[entry], &[]);
    ModelAssets::new(Shelf::default(), &cat).expect("arm ModelAssets")
}

fn record_case(
    out: &mut Vec<(String, Selection)>,
    case_name: &str,
    for_post: bool,
    register: impl FnOnce(&mut Renderer),
) {
    let mut r = if for_post {
        Renderer::for_post(Capabilities::default(), 1, 1)
    } else {
        Renderer::new(Capabilities::default(), 1, 1)
    };
    r.record_selections().expect("record_selections");
    register(&mut r);
    for (idx, sel) in r.selections().into_iter().enumerate() {
        let sel = sel.unwrap_or_else(|| panic!("{case_name}[{idx}] missing selection"));
        out.push((format!("{case_name}[{idx}]"), sel));
    }
}

/// Runs every production registration path across all nine game render and
/// environment crates and returns the deterministic list of `(case, Selection)`.
pub fn collect_golden_selections(arm_hex: &str) -> Vec<(String, Selection)> {
    let mut out = Vec::new();

    // 1. exact-game-2d: Sprites with Pixel, Text, Numbers, Shapes, Particles, particle_layers.
    record_case(&mut out, "2d-sprites-full", false, |r| {
        let plain = [Named::new("plain", Effect::burst(1).life(2).definition())];
        let pixel = PixelArt::new([4; 2]).integer_scale([0; 4]);
        let sprites = Sprites::new(Atlas::flat(2, 2, &[[255; 4], [12, 34, 56, 255]]))
            .shapes()
            .numbers()
            .glyph_set(sample_glyphs(7))
            .text()
            .pixel_art(pixel.clone())
            .particles(&plain)
            .layers(Filter::Nearest, 1, [1; 2])
            .particle_layers();
        r.add(sprites);
        pixel.attach(r, ViewId(0));
    });

    // 2. exact-game-2d: ScreenHud (without and with atlas).
    record_case(&mut out, "2d-screen-hud", false, |r| {
        r.add(Sprites::screen_hud());
    });
    record_case(&mut out, "2d-screen-hud-atlas", false, |r| {
        r.add(Sprites::screen_hud().atlas(Atlas::flat(2, 2, &[[255; 4], [12, 34, 56, 255]])));
    });
    record_case(&mut out, "scaled-scene", true, |r| {
        r.add(exact_game_post::ScaledScene::default());
    });

    // 3. exact-game-3d + terrain + foliage + sky + particles-3d + post (Storm-class full stack).
    record_case(&mut out, "3d-env-post-full", true, |r| {
        let mut solids = Solids::new();
        solids.shape(Shape::plane(1.0, 1.0));
        solids.shadows(
            Shadows::new()
                .cascades(3)
                .size(1024)
                .quality(ShadowQuality::High),
        );
        solids.lamps();
        solids.panes();
        solids.glows();
        solids.effects();
        solids.cloud_shadow();
        solids.translucency();
        solids.mip_lod_bias(-0.75);
        solids.ibl(sample_env_map());
        solids.local_shadows(LocalShadows::new());
        r.add(solids);
        let road = RoadProfile {
            road_half_width: 2.75,
            verge_width: 1.75,
            rut_offset: 1.05,
            rut_width: 0.46,
            rut_depth: 0.075,
            hill_amp: 0.36,
            hill_freq: 0.018,
            road_curve: 0.0,
        };
        r.add(ProceduralTerrain::new(
            3,
            [-180.0, -230.0],
            [180.0, 24.0],
            16,
            16,
            road,
        ));
        r.add(FoliageFieldProducer::new(3));
        r.add(VolumetricSky::new());
        r.add(Particles3D::new());
        r.add(post!(lit; builtins, AmbientOcclusion, Bloom, VolumetricVortex));
    });

    // 4. exact-game-3d: Animated models (Motion vtable / generic path).
    record_case(&mut out, "3d-solids-animated", false, |r| {
        let mut solids = Solids::new();
        solids.shape(Shape::plane(1.0, 1.0));
        let (animated, _state) = solids
            .animated_models(arm_model_assets(arm_hex), 1, 4)
            .expect("animated_models");
        r.add(animated);
    });

    // 5. exact-game-3d: Socketed models (Sockets<true> + socket_lamps vtable / generic path).
    record_case(&mut out, "3d-solids-socketed", false, |r| {
        let mut solids = Solids::new();
        solids.shape(Shape::plane(1.0, 1.0));
        let (mut socketed, _state) = solids
            .socket_models(arm_model_assets(arm_hex), 1, 4)
            .expect("socket_models");
        socketed.socket_lamps();
        r.add(socketed);
    });

    // 6. exact-game-mesh: Meshes producer.
    record_case(&mut out, "mesh-default", false, |r| {
        let mut meshes = Meshes::new();
        meshes.model(MeshModel {
            vertices: vec![
                MeshVertex {
                    position: Vec3::new(-0.5, 0.0, 0.0),
                    colour: [255; 4],
                },
                MeshVertex {
                    position: Vec3::new(0.5, 0.0, 0.0),
                    colour: [255; 4],
                },
                MeshVertex {
                    position: Vec3::new(0.0, 1.0, 0.0),
                    colour: [255; 4],
                },
            ],
            indices: vec![0, 1, 2],
            parts: vec![MeshPart {
                indices: 0..3,
                pose: Pose::IDENTITY,
                tint: [255; 4],
            }],
        });
        r.add(meshes);
    });

    // 7. exact-game-id-pass: baked-key frame construction + canonical geometry_id_selection().
    let id_scene = IdScene {
        width: 8,
        height: 8,
        items: vec![IdDrawItem {
            id: 1,
            mvp: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            vertices: vec![
                IdVertex {
                    position: [-0.5, -0.5, 0.5],
                    uv: [0.0, 0.0],
                },
                IdVertex {
                    position: [0.5, -0.5, 0.5],
                    uv: [1.0, 0.0],
                },
                IdVertex {
                    position: [0.0, 0.5, 0.5],
                    uv: [0.5, 1.0],
                },
            ],
            indices: vec![0, 1, 2],
            alpha_mask: None,
        }],
    };
    let id_frame =
        build_geometry_id_frame_with_shader(&id_scene, 0, 1, 1, Some(ShaderKey([0x22; 32])))
            .expect("build_geometry_id_frame_with_shader");
    assert!(!id_frame.commands.is_empty());
    out.push(("id-pass-geometry".into(), geometry_id_selection()));

    out
}

/// Formats selections into canonical TSV rows (`case\tname\tword0,word1,...`).
pub fn format_golden_selections(rows: &[(String, Selection)]) -> String {
    let mut text = String::new();
    for (case_name, sel) in rows {
        text.push_str(case_name);
        text.push('\t');
        text.push_str(&sel.name);
        text.push('\t');
        for (i, w) in sel.words.iter().enumerate() {
            if i > 0 {
                text.push(',');
            }
            text.push_str(&w.to_string());
        }
        text.push('\n');
    }
    text
}
