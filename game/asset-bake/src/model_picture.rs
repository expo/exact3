//! Colour pictures are resampled and filtered in linear light before storage.

use crate::{compress, png, Fault, Seeds};
use exact_game_asset::model_picture::{self, Encoding, CLASSES};
use exact_game_asset::AssetBundle;
use exact_game_core::math;

/// Decodes a PNG once, refusing its dimensions before allocating its pixels,
/// and emits a version-1 uncompressed RGBA8 mip chain.
pub fn bake(bytes: &[u8], srgb: bool, seeds: Seeds) -> Result<Vec<u8>, Fault> {
    bake_encoded(bytes, srgb, Encoding::Rgba8, seeds)
}

/// Decodes a PNG (or validates a bounded pre-encoded KTX2 matching `encoding`)
/// and emits a validated `EXAR` v1 (RGBA8) or v2 (ASTC 4×4, ASTC 8×8, BC7) mip chain.
pub fn bake_encoded(
    bytes: &[u8],
    srgb: bool,
    encoding: Encoding,
    seeds: Seeds,
) -> Result<Vec<u8>, Fault> {
    if bytes.starts_with(&compress::KTX2_MAGIC) {
        let (found, record) = compress::ingest_ktx2(bytes, srgb)?;
        if found != encoding {
            return Err(Fault::new(
                "A-model-picture",
                format!("KTX2 encoding `{found:?}` does not match requested `{encoding:?}`"),
                "supply a KTX2 matching the requested encoding, or encode from PNG",
            ));
        }
        return Ok(record);
    }
    let (size, all) = build_rgba_chain(bytes, srgb, seeds)?;
    compress::encode_chain(&all, size, srgb, encoding)
}

/// Validates and converts an uncompressed, top-left, complete-mip KTX2 file
/// (`ASTC 4×4`, `ASTC 8×8`, or `BC7`) into an `EXAR` v2 model-picture record.
pub fn bake_ktx2(bytes: &[u8], srgb: bool) -> Result<Vec<u8>, Fault> {
    compress::ingest_ktx2(bytes, srgb).map(|(_, record)| record)
}

/// Decodes a PNG and resamples its complete RGBA8 mip chain (exact IEEE `f32`,
/// no FMA, `exact_game_core::math::powf`) so multiple encodings share one decode.
pub(crate) fn build_rgba_chain(
    bytes: &[u8],
    srgb: bool,
    seeds: Seeds,
) -> Result<(u32, Vec<u8>), Fault> {
    let (size, mut all, linear) = first_level(bytes, srgb, seeds)?;
    all.reserve_exact(Encoding::Rgba8.chain_bytes(size) - all.len());
    let mut start = 0;
    let mut side = size;
    while side > 1 {
        let next = resample(&all[start..], [side, side], side / 2, &linear);
        start = all.len();
        all.extend(next);
        side /= 2;
    }
    Ok((size, all))
}

fn picture_fault(why: String) -> Fault {
    Fault::new(
        "A-model-picture",
        why,
        "export a PNG of at most 1024 pixels on either side",
    )
}

fn first_level(
    bytes: &[u8],
    srgb: bool,
    seeds: Seeds,
) -> Result<(u32, Vec<u8>, [f32; 256]), Fault> {
    let [width, height] = png::size(bytes, seeds).map_err(picture_fault)?;
    let size = CLASSES
        .into_iter()
        .find(|n| width.max(height) <= *n)
        .ok_or_else(|| picture_fault("picture exceeds the largest size class".into()))?;
    let img = png::decode(bytes, seeds).map_err(picture_fault)?;
    let linear: [f32; 256] = std::array::from_fn(|i| {
        let s = i as f32 / 255.0;
        if !srgb {
            s
        } else if s <= 0.04045 {
            s / 12.92
        } else {
            math::powf((s + 0.055) / 1.055, 2.4)
        }
    });
    let level = if [width, height] == [size; 2] {
        img.rgba
    } else {
        resample(&img.rgba, [width, height], size, &linear)
    };
    Ok((size, level, linear))
}

fn resample(pixels: &[u8], source: [u32; 2], size: u32, linear: &[f32; 256]) -> Vec<u8> {
    let encode = |f: f32| {
        let hi = linear.partition_point(|v| *v < f).clamp(1, 255);
        if f - linear[hi - 1] < linear[hi] - f {
            (hi - 1) as u8
        } else {
            hi as u8
        }
    };
    let axis = |extent: u32| {
        (0..size).map(move |i| {
            let at = (i as f32 + 0.5) * extent as f32 / size as f32 - 0.5;
            let base = math::floor(at) as i32;
            let f = at - base as f32;
            let index = |x: i32| x.clamp(0, extent as i32 - 1) as usize;
            [(index(base), 1.0 - f), (index(base + 1), f)]
        })
    };
    let columns: Vec<_> = axis(source[0]).collect();
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for rows in axis(source[1]) {
        for &column in &columns {
            let mut value = [0.0f32; 4];
            for (y, wy) in rows {
                for (x, wx) in column {
                    let p = &pixels[(y * source[0] as usize + x) * 4..][..4];
                    let weight = wx * wy;
                    for k in 0..3 {
                        value[k] += weight * linear[p[k] as usize];
                    }
                    value[3] += weight * (p[3] as f32 / 255.0);
                }
            }
            out.extend(value[..3].iter().map(|v| encode(*v)));
            out.push((value[3] * 255.0 + 0.5) as u8);
        }
    }
    out
}

/// Decodes a PNG once, generates a linear-light mip chain, and encodes every mip
/// level as deterministic pure-integer ASTC 4x4 LDR (`Encoding::Astc4x4`, LLP 1226.001 D2).
pub fn bake_astc4x4(bytes: &[u8], srgb: bool, seeds: Seeds) -> Result<Vec<u8>, Fault> {
    let (size, mut level, linear) = first_level(bytes, srgb, seeds)?;
    let mut all_blocks = Vec::with_capacity(model_picture::Encoding::Astc4x4.chain_bytes(size));
    let mut side = size;
    loop {
        all_blocks.extend(crate::astc::encode_image_4x4(&level, side, side));
        if side == 1 {
            break;
        }
        level = resample(&level, [side, side], side / 2, &linear);
        side /= 2;
    }
    model_picture::write_encoded(size, srgb, model_picture::Encoding::Astc4x4, &all_blocks)
        .map_err(|_| picture_fault("invalid ASTC 4x4 mip chain".into()))
}

/// Transcodes a baked uncompressed RGBA8 `ModelPicture` record directly into a
/// deterministic pure-integer ASTC 4x4 LDR record (`Encoding::Astc4x4`, LLP 1226.001 D2).
pub fn transcode_record_to_astc4x4(rgba_record: &[u8]) -> Result<Vec<u8>, Fault> {
    let fault = |why: &str| {
        Fault::new(
            "A-model-picture",
            why.into(),
            "supply a valid uncompressed RGBA8 model picture record",
        )
    };
    let parsed = model_picture::Mips::read(rgba_record)
        .map_err(|_| fault("invalid model picture record"))?;
    if parsed.encoding != model_picture::Encoding::Rgba8 {
        return Err(fault("expected an uncompressed RGBA8 model picture record"));
    }
    let mut all_blocks =
        Vec::with_capacity(model_picture::Encoding::Astc4x4.chain_bytes(parsed.size));
    for mip in 0..parsed.levels() {
        let (side, level) = parsed
            .level(mip)
            .ok_or_else(|| fault("missing mip level in model picture record"))?;
        all_blocks.extend(crate::astc::encode_image_4x4(level, side, side));
    }
    model_picture::write_encoded(
        parsed.size,
        parsed.srgb,
        model_picture::Encoding::Astc4x4,
        &all_blocks,
    )
    .map_err(|_| fault("invalid ASTC 4x4 mip chain"))
}

/// Builds a deduplicated dual-family [`exact_game_asset::AssetBundle`] (`Rgba8`
/// fallback plus pure-integer `Astc4x4` LDR) from a [`crate::Baked`] output
/// (LLP 1226.001 D2/D3). Shared non-picture records (such as `Kind::Model`) are
/// stored once in the bundle's record store.
pub fn build_dual_family_bundle(baked: &crate::Baked) -> Result<AssetBundle, Fault> {
    bake_dual_family(baked).map(|(bundle, _)| bundle)
}

/// Returns the verified bundle and the exact bytes to deliver.
pub fn bake_dual_family(baked: &crate::Baked) -> Result<(AssetBundle, Vec<u8>), Fault> {
    use exact_game_asset::catalogue::{self, Catalogue, Cells};
    use exact_game_asset::{AssetFamily, Kind};
    use exact_game_core::data::Hasher;
    use std::collections::BTreeMap;

    let fault = |why: String| {
        Fault::new(
            "A-bundle",
            why,
            "supply a valid baked catalogue and its records",
        )
    };
    let cat = Catalogue::read(&baked.catalogue)
        .map_err(|e| fault(format!("invalid baked catalogue: {}", e.code())))?;

    let mut by_digest = BTreeMap::<u64, Vec<u8>>::new();
    for (digest, bytes) in &baked.records {
        by_digest.insert(*digest, bytes.to_vec());
    }

    let mut astc_entries = Vec::with_capacity(cat.len());
    let mut astc_rects = Vec::new();
    let mut transcoded = BTreeMap::<u64, (u64, Vec<u8>)>::new();

    for i in 0..cat.len() {
        let mut entry = cat
            .entry(i)
            .ok_or_else(|| fault("missing catalogue entry".into()))?;
        if let Cells::Rects { count, .. } = entry.cells {
            let first = astc_rects.len() as u32;
            for r in 0..count {
                let rect = cat
                    .rect(&entry, r)
                    .ok_or_else(|| fault("missing named rectangle".into()))?;
                astc_rects.push(rect);
            }
            entry.cells = Cells::Rects { first, count };
        }
        if entry.kind == Kind::ModelPicture {
            let (new_digest, new_len) = if let Some((d, b)) = transcoded.get(&entry.digest) {
                (*d, b.len())
            } else {
                let rgba_rec = by_digest
                    .get(&entry.digest)
                    .ok_or_else(|| fault(format!("missing record {:016x}", entry.digest)))?;
                let astc_rec = transcode_record_to_astc4x4(rgba_rec)?;
                let mut h = Hasher::new();
                h.bytes(&astc_rec);
                let new_digest = h.finish();
                let len = astc_rec.len();
                transcoded.insert(entry.digest, (new_digest, astc_rec));
                (new_digest, len)
            };
            entry.digest = new_digest;
            entry.bytes =
                u32::try_from(new_len).map_err(|_| fault("ASTC record length overflow".into()))?;
            entry.keepers = model_picture::Encoding::Astc4x4 as u32;
        }
        astc_entries.push(entry);
    }

    for (_, (new_digest, astc_rec)) in transcoded {
        by_digest.insert(new_digest, astc_rec);
    }

    let astc_catalogue = catalogue::write(cat.layer, cat.pools, &astc_entries, &astc_rects);
    let family = |encoding, catalogue| AssetFamily {
        encoding,
        catalogue,
    };
    let wire = AssetBundle {
        families: vec![
            family(Encoding::Rgba8, baked.catalogue.clone()),
            family(Encoding::Astc4x4, astc_catalogue),
        ],
        records: by_digest.into_iter().collect(),
    }
    .encode()
    .map_err(|e| fault(format!("asset bundle encode refused: {}", e.code())))?;
    let decoded = AssetBundle::decode(&wire)
        .map_err(|e| fault(format!("asset bundle decode refused: {}", e.code())))?;
    Ok((decoded, wire))
}
