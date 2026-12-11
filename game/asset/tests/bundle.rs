use exact_game_asset::catalogue::{self, Cells, Entry};
use exact_game_asset::model_picture::{self, Encoding};
use exact_game_asset::{AssetBundle, AssetFamily, Kind, Place, Refused, Sampling};
use exact_game_core::data::Hasher;
use exact_gpu_device::Capabilities;

fn hash(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

#[test]
fn asset_bundle_roundtrip_selects_astc_when_granted_and_rgba8_otherwise() {
    let rgba_rec =
        model_picture::write(256, true, &vec![255u8; Encoding::Rgba8.chain_bytes(256)]).unwrap();
    let astc_rec = model_picture::write_encoded(
        256,
        true,
        Encoding::Astc4x4,
        &vec![0xFFu8; Encoding::Astc4x4.chain_bytes(256)],
    )
    .unwrap();
    let mk_cat = |rec: &[u8], enc: Encoding| {
        catalogue::write(
            256,
            [1, 1],
            &[Entry {
                handle: 1,
                digest: hash(rec),
                group: 1,
                bytes: rec.len() as u32,
                kind: Kind::ModelPicture,
                place: Place::Unplaced,
                sampling: Sampling::Linear,
                border: 1,
                layer: 0,
                origin: [0, 0],
                size: [256, 256],
                cells: Cells::Grid([9, 1]),
                keepers: enc as u32,
            }],
            &[],
        )
    };
    let mut records = vec![
        (hash(&rgba_rec), rgba_rec.clone()),
        (hash(&astc_rec), astc_rec.clone()),
    ];
    records.sort_by_key(|r| r.0);
    let bundle = AssetBundle {
        families: vec![
            AssetFamily {
                encoding: Encoding::Rgba8,
                catalogue: mk_cat(&rgba_rec, Encoding::Rgba8),
            },
            AssetFamily {
                encoding: Encoding::Astc4x4,
                catalogue: mk_cat(&astc_rec, Encoding::Astc4x4),
            },
        ],
        records,
    };
    let wire = bundle.encode().unwrap();
    let decoded = AssetBundle::decode(&wire).unwrap();
    assert_eq!(decoded, bundle);

    let astc_fam = decoded
        .select(Capabilities::TEXTURE_COMPRESSION_ASTC)
        .unwrap();
    assert_eq!(astc_fam.encoding, Encoding::Astc4x4);
    assert_eq!(decoded.records_for(astc_fam).unwrap().len(), 1);

    let rgba_fam = decoded.select(Capabilities::default()).unwrap();
    assert_eq!(rgba_fam.encoding, Encoding::Rgba8);
    assert_eq!(decoded.records_for(rgba_fam).unwrap().len(), 1);

    let rgba_m = decoded.family_metrics(Encoding::Rgba8).unwrap();
    let astc_m = decoded.family_metrics(Encoding::Astc4x4).unwrap();
    assert!(astc_m.gpu_texture_bytes * 3 < rgba_m.gpu_texture_bytes);

    // Seeded corruption in record payload is refused by digest check.
    let mut bad = wire.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0x01;
    assert_eq!(AssetBundle::decode(&bad), Err(Refused::Digest));

    // Seeded missing record referenced by a family catalogue is refused.
    let mut incomplete = bundle.clone();
    incomplete.records.pop();
    assert_eq!(incomplete.encode(), Err(Refused::Absent));
}

#[test]
fn asset_bundle_decode_refuses_oversized_rec_count_without_allocating() {
    let empty_cat = catalogue::write(256, [1, 1], &[], &[]);
    let mut hostile = Vec::new();
    hostile.extend_from_slice(&exact_game_asset::ASSET_BUNDLE_MAGIC);
    hostile.push(1); // 1 family
    hostile.push(Encoding::Rgba8 as u8);
    hostile.extend_from_slice(&(empty_cat.len() as u32).to_le_bytes());
    hostile.extend_from_slice(&empty_cat);
    hostile.extend_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(AssetBundle::decode(&hostile), Err(Refused::Short));
}

#[test]
fn asset_bundle_select_fails_closed_and_validates_family_encoding_consistency() {
    let rgba_rec =
        model_picture::write(256, true, &vec![255u8; Encoding::Rgba8.chain_bytes(256)]).unwrap();
    let astc_rec = model_picture::write_encoded(
        256,
        true,
        Encoding::Astc4x4,
        &vec![0xFFu8; Encoding::Astc4x4.chain_bytes(256)],
    )
    .unwrap();
    let mk_cat = |rec: &[u8], enc: Encoding| {
        catalogue::write(
            256,
            [1, 1],
            &[Entry {
                handle: 1,
                digest: hash(rec),
                group: 1,
                bytes: rec.len() as u32,
                kind: Kind::ModelPicture,
                place: Place::Unplaced,
                sampling: Sampling::Linear,
                border: 1,
                layer: 0,
                origin: [0, 0],
                size: [256, 256],
                cells: Cells::Grid([9, 1]),
                keepers: enc as u32,
            }],
            &[],
        )
    };
    let astc_cat = mk_cat(&astc_rec, Encoding::Astc4x4);
    let astc_only = AssetBundle {
        families: vec![AssetFamily {
            encoding: Encoding::Astc4x4,
            catalogue: astc_cat.clone(),
        }],
        records: vec![(hash(&astc_rec), astc_rec.clone())],
    };
    assert_eq!(astc_only.select(Capabilities::default()), None);
    assert_eq!(
        astc_only
            .select(Capabilities::TEXTURE_COMPRESSION_ASTC)
            .map(|f| f.encoding),
        Some(Encoding::Astc4x4)
    );

    // Mismatched family encoding vs catalogue ModelPicture keepers is refused on encode and decode.
    let mismatched = AssetBundle {
        families: vec![AssetFamily {
            encoding: Encoding::Rgba8,
            catalogue: astc_cat.clone(),
        }],
        records: vec![(hash(&astc_rec), astc_rec.clone())],
    };
    assert_eq!(mismatched.encode(), Err(Refused::Field));

    let mut raw_mismatch = Vec::new();
    raw_mismatch.extend_from_slice(&exact_game_asset::ASSET_BUNDLE_MAGIC);
    raw_mismatch.push(1);
    raw_mismatch.push(Encoding::Rgba8 as u8);
    raw_mismatch.extend_from_slice(&(astc_cat.len() as u32).to_le_bytes());
    raw_mismatch.extend_from_slice(&astc_cat);
    raw_mismatch.extend_from_slice(&1u32.to_le_bytes());
    raw_mismatch.extend_from_slice(&hash(&astc_rec).to_le_bytes());
    raw_mismatch.extend_from_slice(&(astc_rec.len() as u32).to_le_bytes());
    raw_mismatch.extend_from_slice(&astc_rec);
    assert_eq!(AssetBundle::decode(&raw_mismatch), Err(Refused::Field));

    // Duplicate family encoding is refused on encode and decode.
    let rgba_cat = mk_cat(&rgba_rec, Encoding::Rgba8);
    let duplicate = AssetBundle {
        families: vec![
            AssetFamily {
                encoding: Encoding::Rgba8,
                catalogue: rgba_cat.clone(),
            },
            AssetFamily {
                encoding: Encoding::Rgba8,
                catalogue: rgba_cat.clone(),
            },
        ],
        records: vec![(hash(&rgba_rec), rgba_rec.clone())],
    };
    assert_eq!(duplicate.encode(), Err(Refused::Order));

    let mut raw_dup = Vec::new();
    raw_dup.extend_from_slice(&exact_game_asset::ASSET_BUNDLE_MAGIC);
    raw_dup.push(2);
    for _ in 0..2 {
        raw_dup.push(Encoding::Rgba8 as u8);
        raw_dup.extend_from_slice(&(rgba_cat.len() as u32).to_le_bytes());
        raw_dup.extend_from_slice(&rgba_cat);
    }
    raw_dup.extend_from_slice(&1u32.to_le_bytes());
    raw_dup.extend_from_slice(&hash(&rgba_rec).to_le_bytes());
    raw_dup.extend_from_slice(&(rgba_rec.len() as u32).to_le_bytes());
    raw_dup.extend_from_slice(&rgba_rec);
    assert_eq!(AssetBundle::decode(&raw_dup), Err(Refused::Order));
}
