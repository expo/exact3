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
