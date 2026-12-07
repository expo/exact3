use super::*;
use exact_gpu_device::{
    ByteRange, ComputePipelineDesc, Handle, ShaderEntryReflection, ShaderReflection, Stages,
    VertexAttribute, VertexFormat, VertexStep,
};
use exact_gpu_manifest::{
    encode_metal_manifest, encode_vulkan_manifest, BakedMetalVariant, MetalAbi, MetalStageSlots,
};

const PERIOD: u64 = 16_666_667;
const SMALL_VIEW: ViewFacts = ViewFacts {
    points: [272.0, 272.0],
    scale: 1.0,
    safe: [0.0; 4],
};

fn drift_spec() -> BakeSpec {
    BakeSpec {
        name: "drift",
        renderer: RendererKind::Standard,
        producers: exact_game_drift::interactive::producers,
        make_world: |caps, eager| {
            exact_game_drift::hosted_with_bundle_for(
                exact_game_drift::Args::default(),
                None,
                caps,
                eager,
            )
        },
        view: SMALL_VIEW,
        frames: 8,
        period_ns: PERIOD,
        probes: &[],
    }
}

fn greybox_spec() -> BakeSpec {
    BakeSpec {
        name: "greybox",
        renderer: RendererKind::ForPost,
        producers: exact_game_greybox::host::producers,
        make_world: |caps, eager| {
            exact_game_greybox::hosted_with_bundle_for(
                exact_game_greybox::Args::default(),
                None,
                caps,
                eager,
            )
        },
        view: SMALL_VIEW,
        frames: 8,
        period_ns: PERIOD,
        probes: &[],
    }
}

/// Minimal synthetic MTLB container listing the requested functions and no others.
fn mtlb_listing(functions: &[(&str, u8)]) -> Vec<u8> {
    let mut groups = Vec::new();
    for (name, kind) in functions {
        let mut group = Vec::new();
        group.extend(b"NAME");
        group.extend((name.len() as u16 + 1).to_le_bytes());
        group.extend(name.as_bytes());
        group.push(0);
        group.extend(b"TYPE\x01\x00");
        group.push(*kind);
        group.extend(b"ENDT");
        groups.extend((group.len() as u32 + 4).to_le_bytes());
        groups.extend(group);
    }
    let mut bytes = b"MTLB".to_vec();
    bytes.resize(24, 0);
    bytes.extend(40u64.to_le_bytes());
    bytes.extend((groups.len() as u64).to_le_bytes());
    bytes.extend((functions.len() as u32).to_le_bytes());
    bytes.extend(groups);
    bytes
}

#[test]
fn drift_and_greybox_bake_and_verify_end_to_end() {
    for spec in [drift_spec(), greybox_spec()] {
        let report = bake_spec(&spec, TargetKind::Vulkan).expect("Vulkan bake succeeds");
        assert!(report.key_rows > 0);
        assert!(report.shader_count > 0);
        assert!(report.layout_count >= report.shader_count);
        let meta = report.meta_text();
        assert!(meta.contains("renderer=baked\n"), "{meta}");
        assert!(
            meta.contains(&format!("bundle_sha256={}\n", report.bundle_sha256_hex())),
            "{meta}"
        );
        assert!(
            meta.contains(&format!(
                "manifest_sha256={}\n",
                report.manifest_sha256_hex()
            )),
            "{meta}"
        );

        let verified = verify_bundle(&spec, &report.bundle, TargetKind::Vulkan)
            .expect("freshly baked bundle verifies");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        assert_eq!(verified.manifest_sha256, report.manifest_sha256);
        assert_eq!(verified.key_rows, report.key_rows);
    }
}

/// W1 seed 2(a): Swapped two row values in EXGSKEY1 with an intact pinned manifest
/// must be refused by verify_bundle.
#[test]
fn seeded_swapped_shader_key_rows_with_intact_manifest_are_refused() {
    let spec = drift_spec();
    let report = bake_spec(&spec, TargetKind::Vulkan).expect("bake drift");
    let (mut keys, manifest) = ShaderKeys::decode(&report.bundle).expect("decode");
    let selections: Vec<_> = keys.0.keys().cloned().collect();
    assert!(selections.len() >= 2, "drift needs at least 2 key rows");
    let r0 = keys.0[&selections[0]];
    let r1 = keys.0[&selections[1]];
    assert_ne!(r0, r1);
    keys.0.insert(selections[0].clone(), r1);
    keys.0.insert(selections[1].clone(), r0);

    let mut swapped_bundle = keys.encode();
    swapped_bundle.extend_from_slice(manifest);

    let err = verify_bundle(&spec, &swapped_bundle, TargetKind::Vulkan)
        .expect_err("swapped EXGSKEY1 rows must be refused");
    assert!(
        err.contains("disagrees with source-derived expected table"),
        "{err}"
    );
}

/// W1 seed 2(b): Omitting a second vertex layout for an existing ShaderKey must be refused.
#[test]
fn seeded_omitted_second_vertex_layout_for_existing_shader_key_is_refused() {
    let spec = drift_spec();
    let mut captured = capture_shaders(&spec, TargetKind::Vulkan).expect("capture drift");
    let report = bake_spec(&spec, TargetKind::Vulkan).expect("bake drift");
    let validator = open_pinned_spirv_validator().expect("spirv-val");

    // Control passes against the unmodified capture.
    verify_bundle_with_captured(
        spec.name,
        &report.bundle,
        &captured,
        TargetKind::Vulkan,
        Some(&validator),
    )
    .expect("unmodified closure passes");

    // Seed: require an additional distinct vertex layout on an already-present ShaderKey.
    captured.modules[0].layouts.push(vec![VertexLayout {
        stride: 32,
        step: VertexStep::Vertex,
        attributes: vec![VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 0,
            location: 7,
        }],
    }]);

    let err = verify_bundle_with_captured(
        spec.name,
        &report.bundle,
        &captured,
        TargetKind::Vulkan,
        Some(&validator),
    )
    .expect_err("missing second vertex layout for existing ShaderKey must be refused");
    assert!(err.contains("missing expected (shader"), "{err}");
}

/// W1 seed 2(c): Correctly resealed invalid SPIR-V module must be refused by pinned
/// SpirvValidator::validate_module on both drift and greybox.
#[test]
fn seeded_resealed_invalid_spirv_module_is_refused_by_spirv_val() {
    for spec in [drift_spec(), greybox_spec()] {
        let report = bake_spec(&spec, TargetKind::Vulkan).expect("bake");
        let (keys, manifest) = ShaderKeys::decode(&report.bundle).expect("decode keys");
        let mut shaders = decode_vulkan_manifest(manifest).expect("decode manifest");
        // Append an illegal OpTypeVoid %1 instruction after OpFunctionEnd so structural
        // instruction framing in decode_vulkan_manifest still passes once resealed, while
        // spirv-val rejects the invalid SPIR-V module.
        shaders[0].modules[0].extend_from_slice(&[(2u32 << 16) | 19u32, 1u32]);
        shaders[0].manifest_sha256 = shaders[0].digest();
        let resealed_manifest = encode_vulkan_manifest(&shaders).expect("re-encode manifest");

        // Confirm decode_vulkan_manifest alone would have accepted the resealed payload.
        decode_vulkan_manifest(&resealed_manifest)
            .expect("structural manifest decoder accepts resealed invalid SPIR-V");

        let mut tampered_bundle = keys.encode();
        tampered_bundle.extend_from_slice(&resealed_manifest);

        let err = verify_bundle(&spec, &tampered_bundle, TargetKind::Vulkan)
            .expect_err("resealed invalid SPIR-V must be refused by spirv-val");
        assert!(err.contains("spirv-val rejected"), "{err}");
    }
}

/// W1 seed 2(d): Missing or wrong-version spirv-val must fail closed.
#[test]
fn seeded_missing_or_wrong_version_spirv_val_fails_closed() {
    let missing = open_spirv_validator_at("/nonexistent/exact-missing-spirv-val")
        .err()
        .expect("missing spirv-val must fail closed");
    assert!(missing.contains("cannot run spirv-val"), "{missing}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("exact-game-bake-wrong-spv-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fake = dir.join("fake-spirv-val");
        std::fs::write(&fake, "#!/bin/sh\necho 'SPIRV-Tools v2024.0 wrong'\n")
            .expect("write fake spirv-val");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake spirv-val");
        let wrong = open_spirv_validator_at(&fake)
            .err()
            .expect("wrong-version spirv-val must fail closed");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(wrong.contains("version mismatch"), "{wrong}");
    }
}

/// W1 seed 2(e): Metal bundle compiled for IosSimulator where Ios is requested must be refused.
#[test]
fn seeded_metal_target_mismatch_ios_sim_where_ios_requested_is_refused() {
    let wgsl = "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }";
    let key = shader_key(wgsl).expect("key");
    let mut table = ShaderKeys::default();
    table.0.insert(
        exact_game_render_core::Selection {
            name: "synthetic".into(),
            words: vec![1],
        },
        exact_game_render_core::Row::new(key, wgsl),
    );
    let captured = CapturedShaders {
        table: table.clone(),
        modules: vec![CapturedModule {
            key,
            wgsl: wgsl.to_string(),
            layouts: vec![Vec::new()],
        }],
    };
    let reflection = ShaderReflection {
        key,
        entries: vec![ShaderEntryReflection {
            name: "vs".into(),
            stage: Stages::Vertex,
            vertex_inputs: vec![],
            bindings: vec![],
        }],
    };
    let stages = vec![MetalStageSlots {
        entry_wgsl: "vs".into(),
        entry_msl: "vs_".into(),
        stage: Stages::Vertex,
        bindings: vec![],
        vertex_buffer_slots: vec![],
        sizes_buffer_slot: None,
        sizes_buffer_fields: vec![],
        needs_sizes_buffer: false,
        has_vertex_pulling: false,
        max_buffer_slot: 0,
        max_texture_slot: 0,
        max_sampler_slot: 0,
    }];
    let abi = MetalAbi {
        manifest_version: MANIFEST_VERSION,
        target: MetalTarget::IosSimulator,
        min_os: "15.0".into(),
        msl_version: (2, 4),
        math_mode: MetalMathMode::DefaultFast,
        preserve_invariance: true,
        bounds_check_policy: "restrict".into(),
        translator_version: exact_gpu_manifest::SHADER_TRANSLATOR.into(),
        compiler_version: "Apple metal version 32023.155".into(),
    };
    let variant = BakedMetalVariant::new(
        Vec::new(),
        abi,
        reflection,
        stages,
        vec![mtlb_listing(&[("vs_", 0)])],
    );
    let manifest = encode_metal_manifest(&[variant]).expect("encode metal manifest");
    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);

    // Control: matching target (IosSimulator) succeeds.
    verify_bundle_with_captured(
        "synthetic",
        &bundle,
        &captured,
        TargetKind::MetalIosSimulator,
        None,
    )
    .expect("matching IosSimulator target verifies");

    // Seed: requesting Ios refuses the IosSimulator bundle.
    let err =
        verify_bundle_with_captured("synthetic", &bundle, &captured, TargetKind::MetalIos, None)
            .expect_err("IosSimulator bundle must be refused when Ios is requested");
    assert!(err.contains("Metal library target mismatch"), "{err}");
}

/// W1 seed 2(f): Command::CreateComputePipeline emitted during bake capture must fail closed.
#[test]
fn seeded_create_compute_pipeline_during_bake_fails_closed() {
    let mut acc = CaptureAccumulator::default();
    let frame = Frame {
        commands: vec![Command::CreateComputePipeline(
            Handle::new(1, 1),
            ComputePipelineDesc {
                layout: Handle::new(2, 1),
                shader: Handle::new(0, 1),
                entry: ByteRange {
                    offset: 0,
                    length: 0,
                },
            },
        )],
        bytes: Vec::new(),
    };
    let err = acc
        .scan_frame("synthetic", &frame)
        .expect_err("CreateComputePipeline must fail closed during bake");
    assert!(err.contains("CreateComputePipeline"), "{err}");
}

/// W1 seed 2(g): Failed scripted probe admission must fail the bake instead of being swallowed.
#[test]
fn seeded_failed_scripted_probe_admission_fails_bake() {
    let bad_probe = BakeSpec {
        probes: &[ProbeStep {
            frame: 0,
            post: "unsupported_probe_command",
        }],
        ..drift_spec()
    };
    let err = capture_shaders(&bad_probe, TargetKind::Vulkan)
        .expect_err("refused bake probe must fail capture_shaders");
    assert!(err.contains("was refused"), "{err}");
}
