use exact_game_asset::model_picture::{self, Encoding};
use exact_game_asset_bake::astc::{
    decode_block_4x4_reference, encode_block_4x4, encode_image_4x4, encode_void_extent,
};
use exact_game_asset_bake::model_picture::transcode_record_to_astc4x4;
use exact_game_core::data::Hasher;

fn digest(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

/// Canonical 8x8 test image exercising all three ASTC 4x4 encoder paths:
/// - uniform solid block (void-extent)
/// - opaque gradient block (CEM 8 + 3-bit weights)
/// - semi-transparent gradient block (CEM 12 + 2-bit weights)
pub fn canonical_z1_image() -> Vec<u8> {
    let mut rgba = vec![0u8; 8 * 8 * 4];
    for y in 0..8u32 {
        for x in 0..8u32 {
            let off = ((y * 8 + x) * 4) as usize;
            let px = match (x < 4, y < 4) {
                (true, true) => [200, 120, 40, 255],
                (false, true) => [(x * 32) as u8, (255 - y * 40) as u8, 64, 255],
                (true, false) => [32, (x * 50) as u8, (y * 28) as u8, (60 + x * 48) as u8],
                (false, false) => [255, 255, 255, 255],
            };
            rgba[off..off + 4].copy_from_slice(&px);
        }
    }
    rgba
}

#[test]
fn z1_pure_integer_astc4x4_matches_cross_arch_digest_and_roundtrips() {
    // Void-extent solid white matches Khronos ASTC 2D LDR void-extent constant.
    assert_eq!(
        encode_void_extent([255, 255, 255, 255]),
        [
            0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF
        ]
    );
    let solid = [[200u8, 120, 40, 255]; 16];
    let solid_block = encode_block_4x4(&solid);
    assert_eq!(decode_block_4x4_reference(&solid_block), Some(solid));

    // Opaque gradient block (CEM 8 + 3-bit weights) stays within bounded error.
    let mut grad = [[0u8; 4]; 16];
    for (i, px) in grad.iter_mut().enumerate() {
        let t = (i * 17) as u8;
        *px = [t, 255 - t, 128, 255];
    }
    let grad_block = encode_block_4x4(&grad);
    let decoded_grad = decode_block_4x4_reference(&grad_block).expect("valid CEM 8 block");
    for (orig, dec) in grad.iter().zip(decoded_grad.iter()) {
        assert_eq!(dec[3], 255);
        for ch in 0..3 {
            assert!(
                orig[ch].abs_diff(dec[ch]) <= 24,
                "channel {ch} drift too high: orig={} dec={}",
                orig[ch],
                dec[ch]
            );
        }
    }

    // Alpha gradient block (CEM 12 + 2-bit weights) preserves alpha within bounded error.
    let mut alpha_grad = [[0u8; 4]; 16];
    for (i, px) in alpha_grad.iter_mut().enumerate() {
        let t = (i * 16) as u8;
        *px = [40, t, 200, t];
    }
    let alpha_block = encode_block_4x4(&alpha_grad);
    let decoded_alpha = decode_block_4x4_reference(&alpha_block).expect("valid CEM 12 block");
    for (orig, dec) in alpha_grad.iter().zip(decoded_alpha.iter()) {
        for ch in 0..4 {
            assert!(
                orig[ch].abs_diff(dec[ch]) <= 45,
                "alpha channel {ch} drift too high: orig={} dec={}",
                orig[ch],
                dec[ch]
            );
        }
    }

    // Full mip chain transcoding reduces size by 4x at large mips and produces valid Encoding::Astc4x4.
    let mut mip_rgba = vec![0u8; Encoding::Rgba8.chain_bytes(256)];
    for (i, px) in mip_rgba.chunks_exact_mut(4).enumerate() {
        px.copy_from_slice(&[(i % 251) as u8, ((i * 7) % 251) as u8, 90, 255]);
    }
    let rgba_rec = model_picture::write(256, true, &mip_rgba).unwrap();
    let astc_rec = transcode_record_to_astc4x4(&rgba_rec).unwrap();
    let parsed = model_picture::Mips::read(&astc_rec).unwrap();
    assert_eq!(parsed.encoding, Encoding::Astc4x4);
    assert_eq!(parsed.size, 256);
    assert!(parsed.srgb);
    assert_eq!(parsed.levels(), 9);
    assert_eq!(astc_rec.len(), 16 + Encoding::Astc4x4.chain_bytes(256));
    assert!(astc_rec.len() < rgba_rec.len());

    // Deterministic cross-architecture Z1 digest (pinned byte-identical across x86-64, arm64, and wasm32).
    const EXPECTED_Z1_DIGEST: u64 = 0x50df_2bef_54be_a880;
    let encoded_img = encode_image_4x4(&canonical_z1_image(), 8, 8);
    assert_eq!(encoded_img.len(), 4 * 16);
    assert_eq!(digest(&encoded_img), EXPECTED_Z1_DIGEST);
}

#[test]
fn seeded_non_rgba_record_is_refused_by_transcode() {
    let payload = vec![0u8; Encoding::Astc4x4.chain_bytes(256)];
    let astc_rec = model_picture::write_encoded(256, true, Encoding::Astc4x4, &payload).unwrap();
    assert!(transcode_record_to_astc4x4(&astc_rec).is_err());
}
