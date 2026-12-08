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
