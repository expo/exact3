//! End-to-end shader bundle bake and verification W1 tests for Plant Life (LLP 1225.000).
#![cfg(any(target_os = "linux", target_os = "macos"))]
#![forbid(unsafe_code)]

use exact_game_bake::{bake_spec, verify_bundle, BakeSpec, ProbeStep, RendererKind, TargetKind};
use exact_game_host::ViewFacts;
use exact_game_plant_life::contract_hud::{contract_producers, hosted_with_bundle_for};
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
    }
}

#[test]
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
