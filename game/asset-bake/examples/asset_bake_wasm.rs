//! The generated game's bake as wasm (LLP 1183.006 §3 law 3): `outputs` returns
//! the hash of everything the bake writes, which `tests/laws.rs` pins natively.
//! Built for `wasm32-unknown-unknown` and called from Bun.

#![allow(dead_code)]

#[path = "../tests/common/encode.rs"]
mod encode;
#[path = "../tests/common/game.rs"]
mod game;
#[path = "../tests/models/mod.rs"]
mod models;
#[path = "../tests/models/skin.rs"]
mod skin;

use exact_game_asset_bake::{bake, Memo, Seeds};

#[no_mangle]
pub extern "C" fn outputs() -> u64 {
    let baked = bake(&game::game(40, None), &Memo::default(), Seeds::default());
    baked.map_or(0, |b| game::outputs(&b))
}

#[no_mangle]
pub extern "C" fn model_outputs() -> u64 {
    skin::model_digest()
}

#[no_mangle]
pub extern "C" fn astc_z1_digest() -> u64 {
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
    let blocks = exact_game_asset_bake::astc::encode_image_4x4(&rgba, 8, 8);
    let mut h = exact_game_core::data::Hasher::new();
    h.bytes(&blocks);
    h.finish()
}
