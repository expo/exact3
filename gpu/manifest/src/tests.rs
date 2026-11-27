use super::*;
use exact_gpu_device::{VertexAttribute, VertexFormat, VertexLayout, VertexStep};

#[test]
fn fips_180_4_vectors() {
    for (input, expected) in [
        (
            &b""[..],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            &vec![b'a'; 1_000_000],
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
    ] {
        let actual = sha256(input).map(|b| format!("{b:02x}")).concat();
        assert_eq!(actual, expected);
    }
}

#[test]
fn layout_key_tracks_the_complete_layout() {
    let mut layout = VertexLayout {
        stride: 8,
        step: VertexStep::Vertex,
        attributes: vec![VertexAttribute {
            format: VertexFormat::Float32,
            offset: 0,
            location: 0,
        }],
    };
    let digest = |layout: &VertexLayout| vertex_layouts_digest(std::slice::from_ref(layout));
    let base = digest(&layout);
    assert_eq!(base, digest(&layout.clone()));
    assert_ne!(base, vertex_layouts_digest(&[]));
    layout.attributes[0].offset = 4;
    assert_ne!(base, digest(&layout));
}

pub(super) fn variant() -> BakedMetalVariant {
    let key = ShaderKey([4; 32]);
    let stage = Stages::Vertex;
    let entry = "test";
    let data = b"MTLBtest".to_vec();
    let binding = MetalBindingSlot {
        group: 0,
        binding: 1,
        stage,
        buffer: Some(0),
        texture: None,
        sampler: None,
        binding_array_size: None,
    };
    BakedMetalVariant::new(
        vertex_layouts_digest(&[]),
        MetalAbi {
            manifest_version: MANIFEST_VERSION,
            target: MetalTarget::MacOs,
            min_os: "14.0".into(),
            msl_version: (2, 4),
            math_mode: MetalMathMode::Safe,
            preserve_invariance: true,
            bounds_check_policy: "restrict".into(),
            translator_version: "naga-30.0.2".into(),
            compiler_version: "fixture".into(),
        },
        ShaderReflection {
            key,
            entries: vec![exact_gpu_device::ShaderEntryReflection {
                name: entry.into(),
                stage,
                bindings: vec![exact_gpu_device::ShaderBindingReflection {
                    group: 0,
                    binding: 1,
                    visibility: stage,
                    kind: exact_gpu_device::BindingKind::StorageRead,
                    min_binding_size: 4,
                }],
                vertex_inputs: vec![],
            }],
        },
        vec![MetalStageSlots {
            entry_wgsl: entry.into(),
            entry_msl: "test_".into(),
            stage,
            bindings: vec![binding],
            vertex_buffer_slots: vec![1],
            sizes_buffer_slot: Some(30),
            sizes_buffer_fields: vec![Some(0), Some(1)],
            needs_sizes_buffer: true,
            has_vertex_pulling: true,
            max_buffer_slot: 30,
            max_texture_slot: 0,
            max_sampler_slot: 0,
        }],
        data,
    )
}
fn verify(v: &BakedMetalVariant) -> Result<(), String> {
    v.verify(MetalTarget::MacOs, 31, 31, 16)
}

#[test]
fn seeded_corrupted_metallib_digest_is_refused() {
    let mut v = variant();
    verify(&v).unwrap();
    v.metallib[4] ^= 1;
    assert!(verify(&v).unwrap_err().contains("SHA-256"));
    v.metallib[0] = 0;
    v.manifest_sha256 = v.digest();
    assert!(verify(&v).unwrap_err().contains("magic"));
}

#[test]
fn seeded_target_version_key_and_compiler_options_are_refused() {
    let mut v = variant();
    assert!(v.verify(MetalTarget::IosSimulator, 31, 31, 16).is_err());
    v.abi.manifest_version += 1;
    assert!(verify(&v).is_err());
    v.abi.manifest_version = MANIFEST_VERSION;
    v.abi.preserve_invariance = false;
    assert!(verify(&v).is_err());
    v.abi.preserve_invariance = true;
    v.key.0[0] ^= 1;
    assert!(verify(&v).is_err());
}

#[test]
fn seeded_overlapping_and_out_of_range_slots_are_refused() {
    for slot in [0, 30, 31] {
        let mut v = variant();
        v.stages[0].vertex_buffer_slots[0] = slot;
        v.stages[0].sizes_buffer_fields[1] = Some(slot);
        assert!(verify(&v).unwrap_err().contains("slot"));
    }
    for (texture, sampler) in [(Some(31), None), (None, Some(16))] {
        let mut v = variant();
        v.stages[0].bindings[0].texture = texture;
        v.stages[0].bindings[0].sampler = sampler;
        assert!(verify(&v).unwrap_err().contains("slot"));
    }
}

#[test]
fn seeded_swapped_valid_size_fields_are_refused() {
    let mut v = variant();
    verify(&v).unwrap();
    v.stages[0].sizes_buffer_fields.swap(0, 1);
    assert_eq!(verify(&v).unwrap_err(), "Metal manifest SHA-256 mismatch");
}

#[test]
fn seeded_valid_metadata_edits_are_refused() {
    let edits: [fn(&mut BakedMetalVariant); 4] = [
        |v| v.vertex_layouts_hash[0] ^= 1,
        |v| v.abi.min_os.push_str(".1"),
        |v| v.reflection.entries[0].bindings[0].min_binding_size += 4,
        |v| v.stages[0].entry_msl.push('_'),
    ];
    for edit in edits {
        let mut v = variant();
        edit(&mut v);
        assert_eq!(verify(&v).unwrap_err(), "Metal manifest SHA-256 mismatch");
    }
}

#[test]
fn seeded_manifest_file_smoke() {
    let v = variant();
    let bytes = encode_metal_manifest(std::slice::from_ref(&v)).unwrap();
    assert_eq!(decode_metal_manifest(&bytes).unwrap(), [v]);
    let mut extended = bytes.clone();
    extended.push(0);
    assert_eq!(
        decode_metal_manifest(&extended).unwrap_err(),
        "extended Metal manifest file"
    );
    assert!(
        decode_metal_manifest(&bytes[..bytes.len() - 1])
            .unwrap_err()
            .contains("length")
    );
    let mut flipped = bytes;
    *flipped.last_mut().unwrap() ^= 1;
    assert_eq!(
        decode_metal_manifest(&flipped).unwrap_err(),
        "invalid Metal manifest entry: Metal manifest SHA-256 mismatch"
    );
}
