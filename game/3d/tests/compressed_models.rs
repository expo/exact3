//! Block-compressed model texture pools (ASTC 4x4 / ASTC 8x8 / BC7) across
//! catalogue admission, bounded multi-step arrival, device rebuilds, and GPU validation.

use exact_game_3d::{ModelAssets, Solids};
use exact_game_asset::catalogue::{self, Entry};
use exact_game_asset::model::{self, Material, Part, NONE};
use exact_game_asset::model_picture::{self, Encoding};
use exact_game_asset::{Cells, Kind, Place, Refused, Sampling, Shelf};
use exact_game_core::data::{fnv1a, Hasher};
use exact_game_render_core::Renderer;
use exact_gpu_device::{validate, Capabilities, Command, Format, ResourceTable};

/// ASTC 2D LDR void-extent block decoding to solid opaque white.
const ASTC_WHITE_BLOCK: [u8; 16] = [
    0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// BC7 mode 6 solid opaque white (ep0 = ep1 = 255 RGBA, P0 = P1 = 1, zero indices).
const BC7_WHITE_BLOCK: [u8; 16] = [
    0xC0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn encoded_picture(size: u32, srgb: bool, encoding: Encoding) -> Vec<u8> {
    let bytes = encoding.chain_bytes(size);
    let block = match encoding {
        Encoding::Bc7 => &BC7_WHITE_BLOCK,
        _ => &ASTC_WHITE_BLOCK,
    };
    let mut payload = Vec::with_capacity(bytes);
    for _ in 0..(bytes / 16) {
        payload.extend_from_slice(block);
    }
    model_picture::write_encoded(size, srgb, encoding, &payload).unwrap()
}

fn digest_of(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

fn unit_model(pic_handle: u64) -> Vec<u8> {
    let mut vertices = Vec::with_capacity(3 * model::VERTEX);
    for [x, y, z, u, v] in [
        [0.0f32, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0, 1.0],
    ] {
        for f in [x, y, z, 0.0, 0.0, 1.0] {
            vertices.extend_from_slice(&f.to_le_bytes());
        }
        // Packed tangent word at bytes 24..28, UV at bytes 28..36.
        vertices.extend_from_slice(&u32::MAX.to_le_bytes());
        vertices.extend_from_slice(&u.to_le_bytes());
        vertices.extend_from_slice(&v.to_le_bytes());
    }
    let part = Part {
        vertices: [0, 3],
        indices: [0, 3],
        material: 0,
        bounds: [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
    };
    let material = Material {
        base: [1.0, 1.0, 1.0, 1.0],
        emissive: [0.0; 3],
        metallic: 0.0,
        roughness: 0.5,
        cutoff: 0.0,
        flags: 0,
        normal_scale: 1.0,
        occlusion_strength: 1.0,
        pictures: [[0, 0], [NONE, 0], [NONE, 0], [NONE, 0], [NONE, 0]],
    };
    let node = model::Node {
        name: 0,
        parent: NONE,
        mesh: 0,
        matrix: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    };
    model::write(
        &vertices,
        &[0, 1, 2],
        &[part],
        &[material],
        &[node],
        &[pic_handle],
    )
    .unwrap()
}

fn model_entry(handle: u64, group: u64, bytes: &[u8]) -> Entry {
    Entry {
        handle,
        digest: digest_of(bytes),
        group,
        bytes: bytes.len() as u32,
        kind: Kind::Model,
        place: Place::Unplaced,
        sampling: Sampling::Nearest,
        border: 0,
        keepers: 0,
        layer: 0,
        origin: [0, 0],
        size: [3, 3],
        cells: Cells::Grid([1, 1]),
    }
}

fn picture_entry(
    handle: u64,
    group: u64,
    bytes: &[u8],
    size: u32,
    srgb: bool,
    encoding: Encoding,
    layer: u32,
) -> Entry {
    Entry {
        handle,
        digest: digest_of(bytes),
        group,
        bytes: bytes.len() as u32,
        kind: Kind::ModelPicture,
        place: Place::Unplaced,
        sampling: Sampling::Linear,
        border: u32::from(srgb),
        keepers: encoding as u32,
        layer,
        origin: [0, 0],
        size: [size, size],
        cells: Cells::Grid([u32::BITS - size.leading_zeros(), 1]),
    }
}

#[test]
fn compressed_model_pools_arrive_split_and_rebuild_through_gpu_validator() {
    for (encoding, caps, expected_fmt, bound) in [
        (
            Encoding::Astc4x4,
            Capabilities::TEXTURE_COMPRESSION_ASTC,
            Format::Astc4x4UnormSrgb,
            1 << 20,
        ),
        (
            Encoding::Astc8x8,
            Capabilities::TEXTURE_COMPRESSION_ASTC,
            Format::Astc8x8UnormSrgb,
            48,
        ),
        (
            Encoding::Bc7,
            Capabilities::TEXTURE_COMPRESSION_BC,
            Format::Bc7RgbaUnormSrgb,
            48,
        ),
    ] {
        let group_id = fnv1a(b"g");
        let pic_handle = 1u64;
        let model_handle = 2u64;
        let pic = encoded_picture(256, true, encoding);
        let mdl = unit_model(pic_handle);
        let pic_entry = picture_entry(pic_handle, group_id, &pic, 256, true, encoding, 0);
        let mdl_entry = model_entry(model_handle, group_id, &mdl);
        let cat = catalogue::write(0, [0, 0], &[pic_entry, mdl_entry], &[]);

        let shelf = Shelf::default();
        let assets = ModelAssets::new(shelf, &cat).expect("compressed catalogue admitted");

        let mut solids = Solids::new();
        solids.models(assets.clone());
        let mut renderer = Renderer::new(caps, 1, 1);
        renderer.add(solids);
        renderer.layer_bound(256);

        // Model arrival bound <= renderer.layer_bound (256 B) splits 512..1024 B compressed rows.
        let mut arrival = assets.group("g", 256).expect("group started");
        arrival.record(mdl_entry.digest, mdl).expect("model queued");
        arrival
            .record(pic_entry.digest, pic)
            .expect("compressed picture queued");

        let mut table = ResourceTable::new(1, caps);
        let mut saw_compressed_pool = false;
        let mut saw_rgba_unused = false;
        let mut seen_mips = 0u32;

        loop {
            let done = arrival.step(&mut renderer).expect("arrival step");
            let frame = renderer.upload();
            if !frame.commands.is_empty() {
                for cmd in &frame.commands {
                    match cmd {
                        Command::CreateMipTexture(_, desc, levels) => {
                            if desc.format == expected_fmt && desc.size.width == 256 && *levels == 9
                            {
                                saw_compressed_pool = true;
                            }
                        }
                        Command::CreateTexture(_, desc)
                            if desc.layers == 1
                                && desc.size.width == 1
                                && matches!(
                                    desc.format,
                                    Format::Rgba8Unorm | Format::Rgba8UnormSrgb
                                ) =>
                        {
                            saw_rgba_unused = true;
                        }
                        Command::WriteTexture(_, region, _, _, _) if region.width >= 4 => {
                            seen_mips |= 1 << 0;
                        }
                        Command::WriteTextureMip(_, _, _, _, _, mip) => {
                            seen_mips |= 1 << *mip;
                        }
                        _ => {}
                    }
                }
                let changes = validate(&frame, &table)
                    .expect("compressed upload frame must pass gpu/device validator");
                table.commit(changes);
            }
            if done && !renderer.writing() {
                break;
            }
        }

        assert!(
            saw_compressed_pool,
            "expected 256x256 {expected_fmt:?} mip pool"
        );
        assert!(
            saw_rgba_unused,
            "unused model pools should remain 1x1 uncompressed RGBA8"
        );
        assert_eq!(
            seen_mips,
            (1 << 9) - 1,
            "expected writes across all 9 mip levels (0..=8) for {encoding:?}, saw mask {seen_mips:#x}"
        );

        // Device rebuild with small layer_bound must emit valid block-aligned rewrite slices.
        renderer.layer_bound(bound);
        renderer.rebuild(2);
        let mut rebuilt = ResourceTable::new(2, caps);
        let mut rebuilt_mips = 0u32;
        while renderer.writing() {
            let frame = renderer.upload();
            if !frame.commands.is_empty() {
                for cmd in &frame.commands {
                    match cmd {
                        Command::WriteTexture(_, region, _, _, _) if region.width >= 4 => {
                            rebuilt_mips |= 1 << 0;
                        }
                        Command::WriteTextureMip(_, _, _, _, _, mip) => {
                            rebuilt_mips |= 1 << *mip;
                        }
                        _ => {}
                    }
                }
                let changes = validate(&frame, &rebuilt)
                    .expect("rebuilt compressed upload frame must pass gpu/device validator");
                rebuilt.commit(changes);
            }
        }
        assert_eq!(
            rebuilt_mips,
            (1 << 9) - 1,
            "expected rebuilt writes across all 9 mip levels for {encoding:?}, saw mask {rebuilt_mips:#x}"
        );
    }
}

#[test]
fn seeded_mixed_pool_encodings_and_mismatched_arrival_are_refused() {
    let group_id = fnv1a(b"g");
    let astc = encoded_picture(256, true, Encoding::Astc4x4);
    let rgba =
        model_picture::write(256, true, &vec![255u8; Encoding::Rgba8.chain_bytes(256)]).unwrap();

    let e0 = picture_entry(1, group_id, &astc, 256, true, Encoding::Astc4x4, 0);
    let e1 = picture_entry(2, group_id, &rgba, 256, true, Encoding::Rgba8, 1);
    let mixed = catalogue::write(0, [0, 0], &[e0, e1], &[]);
    assert_eq!(
        ModelAssets::new(Shelf::default(), &mixed).err(),
        Some(Refused::Field)
    );

    let mdl = unit_model(1);
    let mdl_entry = model_entry(2, group_id, &mdl);
    let fake_entry = Entry {
        digest: digest_of(&rgba),
        ..e0
    };
    let cat = catalogue::write(0, [0, 0], &[fake_entry, mdl_entry], &[]);
    let assets = ModelAssets::new(Shelf::default(), &cat).unwrap();
    let mut renderer = Renderer::new(Capabilities::TEXTURE_COMPRESSION_ASTC, 1, 1);
    let mut solids = Solids::new();
    solids.models(assets.clone());
    renderer.add(solids);
    let mut arrival = assets.group("g", 1024).unwrap();
    arrival.record(mdl_entry.digest, mdl).unwrap();
    assert_eq!(
        arrival.record(fake_entry.digest, rgba).err(),
        Some((Refused::Unlike, 1))
    );
}
