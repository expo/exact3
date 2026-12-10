//! End-to-end shader bundle bake and verification W1 tests for Plant Life (LLP 1225.000).
#![cfg(any(target_os = "linux", target_os = "macos"))]
#![forbid(unsafe_code)]

use exact_game_bake::{
    bake_spec, capture_shaders, verify_bundle, verify_bundle_with_captured, BakeSpec,
    ComputeShaderDecl, ProbeStep, RenderShaderDecl, RendererKind, TargetKind,
};
use exact_game_host::ViewFacts;
use exact_game_plant_life::contract_hud::{contract_producers, hosted_with_bundle_for};
use exact_game_plant_life::indirect_ambient::{
    ambient_cull_selection, ambient_mote_selection, ambient_mote_vertex_layout, AMBIENT_MOTE_WGSL,
    CULL_AMBIENT_WGSL,
};
use exact_game_plant_life::Args;
use exact_game_render_core::ShaderKeys;
use exact_gpu_manifest::{decode_vulkan_manifest, encode_vulkan_manifest};

const PROBES: &[ProbeStep] = &[
    ProbeStep {
        frame: 1,
        post: "act",
    },
    ProbeStep {
        frame: 2,
        post: "water",
    },
    ProbeStep {
        frame: 3,
        post: "away 3600",
    },
    ProbeStep {
        frame: 4,
        post: "look 1",
    },
    ProbeStep {
        frame: 5,
        post: "look 2",
    },
    ProbeStep {
        frame: 6,
        post: "look 3",
    },
];

fn ambient_compute_decls(_caps: exact_gpu_device::Capabilities) -> Vec<ComputeShaderDecl> {
    let sel = ambient_cull_selection();
    vec![ComputeShaderDecl {
        name: sel.name,
        words: sel.words,
        wgsl: CULL_AMBIENT_WGSL.into(),
    }]
}

fn ambient_render_decls(_caps: exact_gpu_device::Capabilities) -> Vec<RenderShaderDecl> {
    let sel = ambient_mote_selection();
    vec![RenderShaderDecl {
        name: sel.name,
        words: sel.words,
        wgsl: AMBIENT_MOTE_WGSL.into(),
        layouts: vec![vec![ambient_mote_vertex_layout()]],
    }]
}

fn spec() -> BakeSpec {
    BakeSpec {
        name: "plant-life",
        renderer: RendererKind::ForPost,
        producers: contract_producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        },
        frames: 8,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: Some(ambient_compute_decls),
        render_shaders: Some(ambient_render_decls),
    }
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "requires pinned SPIRV-Tools 2025.1 spirv-val"
)]
fn plant_life_vulkan_bundle_bakes_verifies_and_refuses_seeded_mutations() {
    let spec = spec();
    let report = bake_spec(&spec, TargetKind::Vulkan).expect("plant-life Vulkan bake succeeds");
    assert!(report.key_rows >= 2);
    assert!(report.shader_count > 0);

    let verified = verify_bundle(&spec, &report.bundle, TargetKind::Vulkan)
        .expect("plant-life Vulkan bundle verifies");
    assert_eq!(verified.bundle_sha256, report.bundle_sha256);

    // Seed 1: swap two EXGSKEY1 row values while leaving the manifest untouched.
    let (mut keys, manifest) = ShaderKeys::decode(&report.bundle).expect("decode keys");
    let selections: Vec<_> = keys.0.keys().cloned().collect();
    let r0 = keys.0[&selections[0]];
    let r1 = keys.0[&selections[1]];
    assert_ne!(r0, r1);
    keys.0.insert(selections[0].clone(), r1);
    keys.0.insert(selections[1].clone(), r0);
    let mut swapped = keys.encode();
    swapped.extend_from_slice(manifest);
    let err = verify_bundle(&spec, &swapped, TargetKind::Vulkan)
        .expect_err("swapped plant-life EXGSKEY1 rows must be refused");
    assert!(
        err.contains("disagrees with source-derived expected table"),
        "{err}"
    );

    // Seed 2: corrupt SPIR-V and reseal manifest; pinned spirv-val must refuse it.
    let (good_keys, good_manifest) = ShaderKeys::decode(&report.bundle).expect("decode good");
    let mut shaders = decode_vulkan_manifest(good_manifest).expect("decode manifest");
    shaders[0].modules[0].extend_from_slice(&[(2u32 << 16) | 19u32, 1u32]);
    shaders[0].manifest_sha256 = shaders[0].digest();
    let resealed = encode_vulkan_manifest(&shaders).expect("re-encode");
    let mut bad_spv = good_keys.encode();
    bad_spv.extend_from_slice(&resealed);
    let err = verify_bundle(&spec, &bad_spv, TargetKind::Vulkan)
        .expect_err("resealed invalid plant-life SPIR-V must be refused by spirv-val");
    assert!(err.contains("spirv-val rejected"), "{err}");
}

#[test]
fn plant_life_textured_dual_family_assets_and_model_shaders_verify_end_to_end() {
    use exact_game_asset::model_picture::Encoding;
    use exact_game_asset::AssetBundle;
    use exact_game_asset_bake::model_picture::build_dual_family_bundle;
    use exact_game_bake::{bake_asset_spec, capture_shaders_with_assets, AssetBakeSpec};
    use exact_game_plant_life::contract_hud::{
        contract_producers_with_assets, hosted_with_assets_for, select_asset_family,
    };
    use exact_gpu_device::Capabilities;

    let described = exact_game_core::authoring::describe::<
        exact_game_plant_life::Drawn,
        exact_game_plant_life::tuning::Tuning,
    >()
    .expect("plant-life description");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let assets_dir =
        std::env::temp_dir().join(format!("plant-life-shader-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&assets_dir);
    let run = std::process::Command::new("bun")
        .arg(fixture.join("art/art.mjs"))
        .arg(assets_dir.join("art"))
        .output()
        .expect("bun runs plant-life art generator");
    assert!(
        run.status.success(),
        "plant-life art generator failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let no_memo = assets_dir.join(".no-memo");
    let prepared = exact_game_asset_bake::prepare_dir(
        &assets_dir,
        &no_memo,
        described.assets.clone(),
        Vec::new(),
        described.hz,
        exact_game_asset_bake::Seeds::default(),
    );
    let _ = std::fs::remove_dir_all(&assets_dir);
    let prepared = prepared.expect("bake plant-life assets");
    let bundle = build_dual_family_bundle(&prepared.baked).expect("dual-family asset bundle");
    let wire = bundle.encode().expect("encode EXASBND1");
    let decoded = AssetBundle::decode(&wire).expect("decode EXASBND1");

    let rgba_metrics = decoded
        .family_metrics(Encoding::Rgba8)
        .expect("rgba8 metrics");
    let astc_metrics = decoded
        .family_metrics(Encoding::Astc4x4)
        .expect("astc4x4 metrics");
    assert!(rgba_metrics.gpu_texture_bytes > 0);
    assert!(
        astc_metrics.gpu_texture_bytes * 3 < rgba_metrics.gpu_texture_bytes,
        "expected ~4x GPU texture reduction: rgba8={} astc4x4={}",
        rgba_metrics.gpu_texture_bytes,
        astc_metrics.gpu_texture_bytes
    );

    // Z3 selection: ASTC granted -> Astc4x4; ASTC absent -> Rgba8.
    let (_, _, enc_with) = select_asset_family(&wire, Capabilities::TEXTURE_COMPRESSION_ASTC)
        .expect("select ASTC family");
    assert_eq!(enc_with, Encoding::Astc4x4);
    let (_, _, enc_without) =
        select_asset_family(&wire, Capabilities::BASE_INSTANCE).expect("select RGBA8 fallback");
    assert_eq!(enc_without, Encoding::Rgba8);

    // Seeded corrupt asset bundle must be refused before mounting.
    let mut bad = wire.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0x01;
    assert!(hosted_with_assets_for(
        Args::default(),
        None,
        Some(&bad),
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        false
    )
    .is_err());

    // Unified art::add_to asset-backed shader bake & verification (P11).
    let producers = |r: &mut exact_game_render_core::Renderer, caps| {
        contract_producers_with_assets(Some(&wire), caps, r)
    };
    let make_world =
        |caps, eager| hosted_with_assets_for(Args::default(), None, Some(&wire), caps, eager);
    let textured_spec = AssetBakeSpec {
        name: "plant-life",
        renderer: RendererKind::ForPost,
        producers: &producers,
        make_world: &make_world,
        view: ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        },
        frames: 8,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: Some(ambient_compute_decls),
        render_shaders: Some(ambient_render_decls),
    };
    #[cfg(target_os = "macos")]
    let target = TargetKind::MetalMacOs;
    #[cfg(target_os = "linux")]
    let target = TargetKind::Vulkan;

    let untextured = bake_spec(&spec(), target).expect("untextured bake");
    let untextured_expected = capture_shaders(&spec(), target).expect("capture untextured");
    #[cfg(target_os = "linux")]
    let validator = Some(exact_game_bake::open_pinned_spirv_validator().expect("pinned spirv-val"));
    #[cfg(target_os = "macos")]
    let validator = None;
    let (mut keys, manifest) = ShaderKeys::decode(&untextured.bundle).expect("decode keys");
    let selections: Vec<_> = keys.0.keys().cloned().collect();
    let (r0, r1) = (keys.0[&selections[0]], keys.0[&selections[1]]);
    assert_ne!(r0, r1);
    keys.0.insert(selections[0].clone(), r1);
    keys.0.insert(selections[1].clone(), r0);
    let mut swapped = keys.encode();
    swapped.extend_from_slice(manifest);
    let err = verify_bundle_with_captured(
        "plant-life",
        &swapped,
        &untextured_expected,
        target,
        validator.as_ref(),
    )
    .expect_err("swapped plant-life EXGSKEY1 rows must be refused");
    assert!(
        err.contains("disagrees with source-derived expected table"),
        "{err}"
    );
    #[cfg(target_os = "macos")]
    {
        let err = verify_bundle_with_captured(
            "plant-life",
            &untextured.bundle,
            &untextured_expected,
            TargetKind::MetalIos,
            None,
        )
        .expect_err("macOS Metal bundle must be refused when MetalIos is requested");
        assert!(err.contains("Metal library target mismatch"), "{err}");
    }
    let textured = bake_asset_spec(&textured_spec, target).expect("textured bake");
    assert_ne!(
        textured.bundle_sha256, untextured.bundle_sha256,
        "textured art::add_to bake must emit ModelAssets shaders distinct from untextured bake"
    );
    assert!(
        textured.layout_count > untextured.layout_count || textured.key_rows > untextured.key_rows,
        "textured art::add_to bake must capture additional ModelAssets vertex layouts: textured=({}, {}) untextured=({}, {})",
        textured.key_rows,
        textured.layout_count,
        untextured.key_rows,
        untextured.layout_count
    );
    let textured_expected =
        capture_shaders_with_assets(&textured_spec, target).expect("capture textured");
    let verified = verify_bundle_with_captured(
        "plant-life",
        &textured.bundle,
        &textured_expected,
        target,
        validator.as_ref(),
    )
    .expect("textured plant-life bundle verifies");
    assert_eq!(verified.bundle_sha256, textured.bundle_sha256);

    // Seeded mismatch: untextured bundle must fail verification against textured AssetBakeSpec.
    assert!(verify_bundle_with_captured(
        "plant-life",
        &untextured.bundle,
        &textured_expected,
        target,
        validator.as_ref()
    )
    .is_err());
}
