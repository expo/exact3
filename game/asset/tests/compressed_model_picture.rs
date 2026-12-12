use exact_game_asset::catalogue::{self, Catalogue, Entry};
use exact_game_asset::model_picture::{self, Encoding, Mips, CLASSES};
use exact_game_asset::{Cells, Kind, Place, Refused, Sampling};

#[test]
fn encoded_model_pictures_round_trip_all_encodings_and_classes() {
    for encoding in [
        Encoding::Rgba8,
        Encoding::Astc4x4,
        Encoding::Astc8x8,
        Encoding::Bc7,
    ] {
        for &size in &CLASSES {
            for srgb in [false, true] {
                let len = encoding.chain_bytes(size);
                let mut payload = vec![0u8; len];
                let mut cursor = 0usize;
                let mut side = size;
                let mut mip = 0u32;
                while side > 0 {
                    let level_len = encoding.level_bytes(side);
                    payload[cursor] = (mip as u8).wrapping_add(11);
                    payload[cursor + level_len - 1] = (mip as u8).wrapping_add(73);
                    cursor += level_len;
                    side >>= 1;
                    mip += 1;
                }
                assert_eq!(cursor, len);

                let record = model_picture::write_encoded(size, srgb, encoding, &payload).unwrap();
                let expected_version = if encoding == Encoding::Rgba8 { 1 } else { 2 };
                assert_eq!(record[5], expected_version);
                assert_eq!(record[8], encoding as u8);

                let mips = Mips::read(&record).unwrap();
                assert_eq!(mips.size, size);
                assert_eq!(mips.srgb, srgb);
                assert_eq!(mips.encoding, encoding);
                assert_eq!(mips.levels(), mip);

                for l in 0..mips.levels() {
                    let (lvl_side, bytes) = mips.level(l).unwrap();
                    assert_eq!(lvl_side, size >> l);
                    assert_eq!(bytes.len(), encoding.level_bytes(lvl_side));
                    assert_eq!(bytes[0], (l as u8).wrapping_add(11));
                    assert_eq!(*bytes.last().unwrap(), (l as u8).wrapping_add(73));
                }
                assert!(mips.level(mips.levels()).is_none());
            }
        }
    }
}

#[test]
fn seeded_malformed_encoded_model_pictures_and_catalogues_are_refused() {
    let payload = vec![0u8; Encoding::Astc4x4.chain_bytes(256)];
    let valid = model_picture::write_encoded(256, true, Encoding::Astc4x4, &payload).unwrap();

    let mut bad = valid.clone();
    bad[8] = 4;
    assert_eq!(Mips::read(&bad).err(), Some(Refused::Field));

    let mut bad = valid.clone();
    bad[9] = 1;
    assert_eq!(Mips::read(&bad).err(), Some(Refused::Field));

    let mut bad_v1 =
        model_picture::write(256, false, &vec![0u8; Encoding::Rgba8.chain_bytes(256)]).unwrap();
    bad_v1[8] = 1;
    assert_eq!(Mips::read(&bad_v1).err(), Some(Refused::Field));

    assert_eq!(
        Mips::read(&valid[..valid.len() - 16]).err(),
        Some(Refused::Length)
    );

    let entry = Entry {
        handle: 1,
        digest: 0x1234,
        group: 1,
        bytes: valid.len() as u32,
        kind: Kind::ModelPicture,
        place: Place::Unplaced,
        sampling: Sampling::Linear,
        border: 1,
        keepers: Encoding::Astc4x4 as u32,
        layer: 0,
        origin: [0, 0],
        size: [256, 256],
        cells: Cells::Grid([9, 1]),
    };
    let cat_bytes = catalogue::write(0, [0, 0], &[entry], &[]);
    let cat = Catalogue::read(&cat_bytes).unwrap();
    assert_eq!(cat.len(), 1);
    assert_eq!(cat.entry(0).unwrap().keepers, Encoding::Astc4x4 as u32);

    let mut wrong_len = cat_bytes.clone();
    let rgba_len = (16 + Encoding::Rgba8.chain_bytes(256) as u32).to_le_bytes();
    wrong_len[28 + 24..28 + 28].copy_from_slice(&rgba_len);
    assert_eq!(Catalogue::read(&wrong_len).err(), Some(Refused::Field));

    let mut bad_enc = cat_bytes;
    bad_enc[28 + 33] = 9;
    assert_eq!(Catalogue::read(&bad_enc).err(), Some(Refused::Field));
}

#[test]
fn multi_variant_catalogue_projects_per_pool_priority_and_strips_excv1() {
    use exact_game_asset::catalogue::Variant;
    use exact_game_asset::model_picture::EncodingSet;

    let pic = |handle: u64, size: u32, srgb: bool, enc: Encoding, layer: u32, digest: u64| Entry {
        handle,
        digest,
        group: 1,
        bytes: (16 + enc.chain_bytes(size)) as u32,
        kind: Kind::ModelPicture,
        place: Place::Unplaced,
        sampling: Sampling::Linear,
        border: u32::from(srgb),
        keepers: enc as u32,
        layer,
        origin: [0, 0],
        size: [size, size],
        cells: Cells::Grid([u32::BITS - size.leading_zeros(), 1]),
    };
    let var = |handle: u64, size: u32, enc: Encoding, digest: u64| Variant {
        handle,
        encoding: enc,
        digest,
        bytes: (16 + enc.chain_bytes(size)) as u32,
    };

    // Pool 0 (256 sRGB): two entries; entry 10 has Astc4x4+Astc8x8+Bc7+Rgba8,
    // entry 11 also has Astc4x4+Astc8x8+Bc7+Rgba8 -> Astc4x4 beats Astc8x8!
    // Pool 1 (512 sRGB): entry 20 has Astc8x8+Bc7+Rgba8 (no Astc4x4) -> picks Astc8x8.
    // Pool 3 (256 linear): entry 30 has Astc4x4+Bc7+Rgba8, entry 31 has Bc7+Rgba8 ONLY
    // -> homogeneous pool rule forces BOTH entry 30 and 31 to Bc7 when all caps granted!
    let entries = [
        pic(10, 256, true, Encoding::Rgba8, 0, 0x1000),
        pic(11, 256, true, Encoding::Rgba8, 1, 0x1100),
        pic(20, 512, true, Encoding::Rgba8, 0, 0x2000),
        pic(30, 256, false, Encoding::Rgba8, 0, 0x3000),
        pic(31, 256, false, Encoding::Rgba8, 1, 0x3100),
    ];
    let variants = [
        var(10, 256, Encoding::Astc4x4, 0x1001),
        var(10, 256, Encoding::Astc8x8, 0x1002),
        var(10, 256, Encoding::Bc7, 0x1003),
        var(11, 256, Encoding::Astc4x4, 0x1101),
        var(11, 256, Encoding::Astc8x8, 0x1102),
        var(11, 256, Encoding::Bc7, 0x1103),
        var(20, 512, Encoding::Astc8x8, 0x2002),
        var(20, 512, Encoding::Bc7, 0x2003),
        var(30, 256, Encoding::Astc4x4, 0x3001),
        var(30, 256, Encoding::Bc7, 0x3003),
        var(31, 256, Encoding::Bc7, 0x3103),
    ];

    // Single-encoding write_with_variants(&[]) is byte-identical to catalogue::write.
    assert_eq!(
        catalogue::write_with_variants(0, [0, 0], &entries, &[], &[]),
        catalogue::write(0, [0, 0], &entries, &[])
    );

    let multi = catalogue::write_with_variants(0, [0, 0], &entries, &[], &variants);
    // Unprojected Catalogue::read refuses raw EXCV1 trailer via exact length check.
    assert_eq!(Catalogue::read(&multi).err(), Some(Refused::Length));

    // All encodings granted: pool 0 -> Astc4x4 (beats Astc8x8), pool 1 -> Astc8x8, pool 3 -> Bc7.
    let all = Catalogue::select_encoding(&multi, EncodingSet::ALL).unwrap();
    let cat = Catalogue::read(&all).unwrap();
    assert_eq!(cat.find(10).unwrap().keepers, Encoding::Astc4x4 as u32);
    assert_eq!(cat.find(10).unwrap().digest, 0x1001);
    assert_eq!(cat.find(11).unwrap().keepers, Encoding::Astc4x4 as u32);
    assert_eq!(cat.find(11).unwrap().digest, 0x1101);
    assert_eq!(cat.find(20).unwrap().keepers, Encoding::Astc8x8 as u32);
    assert_eq!(cat.find(20).unwrap().digest, 0x2002);
    assert_eq!(cat.find(30).unwrap().keepers, Encoding::Bc7 as u32);
    assert_eq!(cat.find(30).unwrap().digest, 0x3003);
    assert_eq!(cat.find(31).unwrap().keepers, Encoding::Bc7 as u32);
    assert_eq!(cat.find(31).unwrap().digest, 0x3103);

    // BC7 + RGBA8 only: every pool projects to Bc7.
    let bc = Catalogue::select_encoding(&multi, EncodingSet::RGBA8.with(Encoding::Bc7)).unwrap();
    let cat = Catalogue::read(&bc).unwrap();
    for h in [10, 11, 20, 30, 31] {
        assert_eq!(cat.find(h).unwrap().keepers, Encoding::Bc7 as u32);
    }

    // ASTC-only (no BC7, with RGBA8): pool 0 -> Astc4x4, pool 1 -> Astc8x8, pool 3 -> Rgba8.
    let astc_rgba = EncodingSet::RGBA8
        .with(Encoding::Astc4x4)
        .with(Encoding::Astc8x8);
    let astc = Catalogue::select_encoding(&multi, astc_rgba).unwrap();
    let cat = Catalogue::read(&astc).unwrap();
    assert_eq!(cat.find(10).unwrap().keepers, Encoding::Astc4x4 as u32);
    assert_eq!(cat.find(20).unwrap().keepers, Encoding::Astc8x8 as u32);
    assert_eq!(cat.find(30).unwrap().keepers, Encoding::Rgba8 as u32);
    assert_eq!(cat.find(31).unwrap().keepers, Encoding::Rgba8 as u32);

    // RGBA8 fallback: every pool projects cleanly to Rgba8.
    let fallback = Catalogue::select_encoding(&multi, EncodingSet::RGBA8).unwrap();
    assert_eq!(fallback, catalogue::write(0, [0, 0], &entries, &[]));
}

#[test]
fn unsupported_encoding_returns_e0839_and_malformed_excv1_is_refused() {
    use exact_game_asset::catalogue::Variant;
    use exact_game_asset::model_picture::EncodingSet;

    assert_eq!(Refused::UnsupportedEncoding.code(), "E0839");

    let astc_only = Entry {
        handle: 1,
        digest: 0xAA,
        group: 1,
        bytes: (16 + Encoding::Astc4x4.chain_bytes(256)) as u32,
        kind: Kind::ModelPicture,
        place: Place::Unplaced,
        sampling: Sampling::Linear,
        border: 1,
        keepers: Encoding::Astc4x4 as u32,
        layer: 0,
        origin: [0, 0],
        size: [256, 256],
        cells: Cells::Grid([9, 1]),
    };
    let single_cat = catalogue::write(0, [0, 0], &[astc_only], &[]);
    assert_eq!(
        Catalogue::select_encoding(&single_cat, EncodingSet::RGBA8),
        Err(Refused::UnsupportedEncoding)
    );
    assert!(Catalogue::select_encoding(&single_cat, EncodingSet::ASTC_4X4).is_ok());

    let valid_multi = catalogue::write_with_variants(
        0,
        [0, 0],
        &[astc_only],
        &[],
        &[Variant {
            handle: 1,
            encoding: Encoding::Bc7,
            digest: 0xBB,
            bytes: (16 + Encoding::Bc7.chain_bytes(256)) as u32,
        }],
    );
    assert_eq!(
        Catalogue::select_encoding(&valid_multi, EncodingSet::RGBA8),
        Err(Refused::UnsupportedEncoding)
    );
    assert!(Catalogue::select_encoding(&valid_multi, EncodingSet::BC7).is_ok());

    let base_len = single_cat.len();
    // Bad EXCV1 magic
    let mut bad_magic = valid_multi.clone();
    bad_magic[base_len + 4] = b'2';
    assert_eq!(
        Catalogue::select_encoding(&bad_magic, EncodingSet::ALL),
        Err(Refused::Magic)
    );
    // Truncated trailer
    assert_eq!(
        Catalogue::select_encoding(&valid_multi[..valid_multi.len() - 4], EncodingSet::ALL),
        Err(Refused::Length)
    );
    // Zero variant count
    let mut zero_count = single_cat.clone();
    zero_count.extend_from_slice(b"EXCV1\0\0\0");
    zero_count.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        Catalogue::select_encoding(&zero_count, EncodingSet::ALL),
        Err(Refused::Empty)
    );
    // Non-zero trailer header padding
    let mut bad_pad = valid_multi.clone();
    bad_pad[base_len + 5] = 1;
    assert_eq!(
        Catalogue::select_encoding(&bad_pad, EncodingSet::ALL),
        Err(Refused::Field)
    );
    // Invalid variant encoding tag (>= 4)
    let mut bad_tag = valid_multi.clone();
    bad_tag[base_len + 12 + 20] = 4;
    assert_eq!(
        Catalogue::select_encoding(&bad_tag, EncodingSet::ALL),
        Err(Refused::Field)
    );
    // Variant byte length mismatch
    let mut bad_len = valid_multi.clone();
    bad_len[base_len + 12 + 16..base_len + 12 + 20].copy_from_slice(&999u32.to_le_bytes());
    assert_eq!(
        Catalogue::select_encoding(&bad_len, EncodingSet::ALL),
        Err(Refused::Field)
    );
    // Variant duplicating base encoding
    let mut dup_base = valid_multi.clone();
    dup_base[base_len + 12 + 20] = Encoding::Astc4x4 as u8;
    assert_eq!(
        Catalogue::select_encoding(&dup_base, EncodingSet::ALL),
        Err(Refused::Field)
    );
    // Unknown handle in variant
    let mut unknown_h = valid_multi.clone();
    unknown_h[base_len + 12..base_len + 20].copy_from_slice(&999u64.to_le_bytes());
    assert_eq!(
        Catalogue::select_encoding(&unknown_h, EncodingSet::ALL),
        Err(Refused::Field)
    );
}

#[test]
fn integrity_tag_substitution_between_astc4x4_and_bc7_caught_by_catalogue_digest() {
    use exact_game_asset::model::{self, Material, Node, Part, NONE};
    use exact_game_asset::{Arrival, Shelf};
    use exact_game_core::data::Hasher;

    let hash_of = |b: &[u8]| {
        let mut h = Hasher::new();
        h.bytes(b);
        h.finish()
    };

    let astc_payload = vec![0xFC; Encoding::Astc4x4.chain_bytes(256)];
    let bc7_payload = vec![0xC0; Encoding::Bc7.chain_bytes(256)];
    let astc_rec =
        model_picture::write_encoded(256, true, Encoding::Astc4x4, &astc_payload).unwrap();
    let bc7_rec = model_picture::write_encoded(256, true, Encoding::Bc7, &bc7_payload).unwrap();
    assert_eq!(
        astc_rec.len(),
        bc7_rec.len(),
        "ASTC 4x4 and BC7 share 16 B/block sizing"
    );

    let mut vertices = Vec::with_capacity(3 * model::VERTEX);
    for [x, y, z, u, v] in [
        [0.0f32, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0, 1.0],
    ] {
        for f in [x, y, z, 0.0, 0.0, 1.0] {
            vertices.extend_from_slice(&f.to_le_bytes());
        }
        vertices.extend_from_slice(&u32::MAX.to_le_bytes());
        vertices.extend_from_slice(&u.to_le_bytes());
        vertices.extend_from_slice(&v.to_le_bytes());
    }
    let mdl = model::write(
        &vertices,
        &[0, 1, 2],
        &[Part {
            vertices: [0, 3],
            indices: [0, 3],
            material: 0,
            bounds: [[0.0; 3], [1.0; 3]],
        }],
        &[Material {
            base: [1.0; 4],
            emissive: [0.0; 3],
            metallic: 0.0,
            roughness: 0.5,
            cutoff: 0.0,
            flags: 0,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            pictures: [[0, 0], [NONE, 0], [NONE, 0], [NONE, 0], [NONE, 0]],
        }],
        &[Node {
            name: 0,
            parent: NONE,
            mesh: 0,
            matrix: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
        }],
        &[10],
    )
    .unwrap();

    for (expected_enc, expected_rec, substituted_rec) in [
        (Encoding::Astc4x4, &astc_rec, &bc7_rec),
        (Encoding::Bc7, &bc7_rec, &astc_rec),
    ] {
        let pic_digest = hash_of(expected_rec);
        let mdl_digest = hash_of(&mdl);
        let pic_e = Entry {
            handle: 10,
            digest: pic_digest,
            group: 1,
            bytes: expected_rec.len() as u32,
            kind: Kind::ModelPicture,
            place: Place::Unplaced,
            sampling: Sampling::Linear,
            border: 1,
            keepers: expected_enc as u32,
            layer: 0,
            origin: [0, 0],
            size: [256, 256],
            cells: Cells::Grid([9, 1]),
        };
        let mdl_e = Entry {
            handle: 20,
            digest: mdl_digest,
            group: 1,
            bytes: mdl.len() as u32,
            kind: Kind::Model,
            place: Place::Unplaced,
            sampling: Sampling::Nearest,
            border: 0,
            keepers: 0,
            layer: 0,
            origin: [0, 0],
            size: [3, 3],
            cells: Cells::Grid([1, 1]),
        };
        let alias = Entry {
            handle: 21,
            ..mdl_e
        };
        let cat = catalogue::write(0, [0, 0], &[pic_e, mdl_e, alias], &[]);
        let shelf = Shelf::default();
        let mut arr = Arrival::models(&shelf, cat, 1, 1024).unwrap();
        let model = mdl.clone();
        let model_ptr = model.as_ptr();
        arr.record(mdl_digest, model).unwrap();
        assert_eq!(
            arr.record(pic_digest, substituted_rec.clone()),
            Err((Refused::Digest, 10))
        );
        assert!(arr.take_record().is_none());
        let picture = expected_rec.clone();
        let picture_ptr = picture.as_ptr();
        arr.record(pic_digest, picture).unwrap();
        let (first, a) = arr.take_record().unwrap();
        let (second, b) = arr.take_record().unwrap();
        let (texture, pixels) = arr.take_record().unwrap();
        assert_eq!((first, second, texture), (mdl_e, alias, pic_e));
        assert_eq!(a, mdl);
        assert_eq!(b, mdl);
        assert_eq!(&pixels, expected_rec);
        assert!(a.as_ptr() == model_ptr || b.as_ptr() == model_ptr);
        assert_eq!(pixels.as_ptr(), picture_ptr);
        assert!(arr.is_complete());
    }
}
