//! Playable PNG moments via private binary `exAc` ancillary chunk (LLP 1183.016 V5;
//! LLP 1183.008.019).
//!
//! Embeds a compact versioned moment envelope (`Identity`, tick, LZ4 `Sim::save()`
//! bytes) into a standard safe-to-copy PNG chunk (`exAc`, protected by PNG CRC-32)
//! for lossless file transfer and drag-and-drop unfreezing in the matching build.

use exact_game_core::{Identity, Tick};

const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
/// Private, safe-to-copy ancillary PNG chunk type (lowercase 1st and 4th bytes).
pub const CHUNK_TYPE: [u8; 4] = *b"exAc";
const MOMENT_MAGIC: [u8; 4] = *b"EX3M";
const MOMENT_VERSION: u16 = 1;
/// Hard safety cap on embedded moment payloads (4 MiB).
pub const MAX_MOMENT_BYTES: usize = 4 << 20;

/// Extracted playable moment payload ready for `Sim::load`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayableMoment {
    pub identity: Identity,
    pub tick: Tick,
    pub save_bytes: Vec<u8>,
}

/// Actionable refusals when decoding a playable PNG moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MomentRefusal {
    NotPng,
    TruncatedChunk,
    CorruptCrc { chunk: [u8; 4] },
    NoMomentChunk,
    InvalidMagic,
    UnsupportedVersion { found: u16 },
    Oversized { bytes: usize, max: usize },
    IdentityMismatch { expected: Identity, found: Identity },
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for part in parts {
        for &byte in *part {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1_u32;
    let mut b = 0_u32;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn append_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = crc32(&[&kind, data]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_envelope(moment: &PlayableMoment) -> Result<Vec<u8>, MomentRefusal> {
    let total = 4 + 2 + 8 + 8 + 8 + 4 + moment.save_bytes.len();
    if total > MAX_MOMENT_BYTES {
        return Err(MomentRefusal::Oversized {
            bytes: total,
            max: MAX_MOMENT_BYTES,
        });
    }
    let mut env = Vec::with_capacity(total);
    env.extend_from_slice(&MOMENT_MAGIC);
    env.extend_from_slice(&MOMENT_VERSION.to_be_bytes());
    env.extend_from_slice(&moment.identity.logic.to_be_bytes());
    env.extend_from_slice(&moment.identity.content.to_be_bytes());
    env.extend_from_slice(&moment.tick.0.to_be_bytes());
    env.extend_from_slice(&(moment.save_bytes.len() as u32).to_be_bytes());
    env.extend_from_slice(&moment.save_bytes);
    Ok(env)
}

fn decode_envelope(data: &[u8]) -> Result<PlayableMoment, MomentRefusal> {
    if data.len() > MAX_MOMENT_BYTES {
        return Err(MomentRefusal::Oversized {
            bytes: data.len(),
            max: MAX_MOMENT_BYTES,
        });
    }
    if data.len() < 34 {
        return Err(MomentRefusal::TruncatedChunk);
    }
    if data[0..4] != MOMENT_MAGIC {
        return Err(MomentRefusal::InvalidMagic);
    }
    let version = u16::from_be_bytes([data[4], data[5]]);
    if version != MOMENT_VERSION {
        return Err(MomentRefusal::UnsupportedVersion { found: version });
    }
    let logic = u64::from_be_bytes(data[6..14].try_into().unwrap());
    let content = u64::from_be_bytes(data[14..22].try_into().unwrap());
    let tick = u64::from_be_bytes(data[22..30].try_into().unwrap());
    let save_len = u32::from_be_bytes(data[30..34].try_into().unwrap()) as usize;
    let total = 34usize
        .checked_add(save_len)
        .ok_or(MomentRefusal::TruncatedChunk)?;
    if total != data.len() {
        return Err(MomentRefusal::TruncatedChunk);
    }
    Ok(PlayableMoment {
        identity: Identity { logic, content },
        tick: Tick(tick),
        save_bytes: data[34..].to_vec(),
    })
}

/// Encodes an RGBA8 image plus `moment` into a valid PNG carrying an `exAc` chunk.
pub fn encode_playable_png(
    width: u32,
    height: u32,
    rgba: &[u8],
    moment: &PlayableMoment,
) -> Result<Vec<u8>, MomentRefusal> {
    assert_eq!(
        rgba.len(),
        (width as usize) * (height as usize) * 4,
        "rgba buffer must match width * height * 4"
    );
    let envelope = encode_envelope(moment)?;

    // Build uncompressed zlib stream (RFC 1950 + stored DEFLATE blocks) for RGBA scanlines.
    let stride = (width as usize) * 4;
    let mut raw = Vec::with_capacity((height as usize) * (1 + stride));
    for y in 0..(height as usize) {
        raw.push(0); // filter type None
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]); // zlib header (no compression)
    let mut offset = 0;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(65_535);
        let is_last = offset + len >= raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let l16 = len as u16;
        zlib.extend_from_slice(&l16.to_le_bytes());
        zlib.extend_from_slice(&(!l16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(64 + zlib.len() + envelope.len());
    png.extend_from_slice(&PNG_SIG);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    append_chunk(&mut png, *b"IHDR", &ihdr);
    append_chunk(&mut png, CHUNK_TYPE, &envelope);
    append_chunk(&mut png, *b"IDAT", &zlib);
    append_chunk(&mut png, *b"IEND", &[]);
    Ok(png)
}

/// Injects an `exAc` playable moment chunk into an existing valid PNG right before `IEND`.
pub fn inject_moment_into_png(
    png_bytes: &[u8],
    moment: &PlayableMoment,
) -> Result<Vec<u8>, MomentRefusal> {
    if png_bytes.len() < 8 || png_bytes[..8] != PNG_SIG {
        return Err(MomentRefusal::NotPng);
    }
    let envelope = encode_envelope(moment)?;
    let mut out = Vec::with_capacity(png_bytes.len() + envelope.len() + 12);
    out.extend_from_slice(&PNG_SIG);
    let mut at = 8;
    let mut injected = false;
    while at < png_bytes.len() {
        let data_start = at.checked_add(8).ok_or(MomentRefusal::TruncatedChunk)?;
        let header_end = at.checked_add(12).ok_or(MomentRefusal::TruncatedChunk)?;
        if header_end > png_bytes.len() {
            return Err(MomentRefusal::TruncatedChunk);
        }
        let len = u32::from_be_bytes(png_bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = png_bytes[at + 4..data_start].try_into().unwrap();
        let data_end = data_start
            .checked_add(len)
            .ok_or(MomentRefusal::TruncatedChunk)?;
        let end = header_end
            .checked_add(len)
            .ok_or(MomentRefusal::TruncatedChunk)?;
        if end > png_bytes.len() {
            return Err(MomentRefusal::TruncatedChunk);
        }
        let data = &png_bytes[data_start..data_end];
        let stored_crc = u32::from_be_bytes(png_bytes[data_end..end].try_into().unwrap());
        if crc32(&[&kind, data]) != stored_crc {
            return Err(MomentRefusal::CorruptCrc { chunk: kind });
        }
        if kind == CHUNK_TYPE {
            // Replace any prior exAc chunk.
            at = end;
            continue;
        }
        if kind == *b"IEND" && !injected {
            append_chunk(&mut out, CHUNK_TYPE, &envelope);
            injected = true;
        }
        out.extend_from_slice(&png_bytes[at..end]);
        at = end;
    }
    if !injected {
        return Err(MomentRefusal::TruncatedChunk);
    }
    Ok(out)
}

/// Extracts and validates the `exAc` playable moment chunk from a PNG, checking
/// PNG signature, chunk CRC-32, envelope framing, and build [`Identity`].
pub fn decode_playable_png(
    png_bytes: &[u8],
    expected_identity: Option<Identity>,
) -> Result<PlayableMoment, MomentRefusal> {
    if png_bytes.len() < 8 || png_bytes[..8] != PNG_SIG {
        return Err(MomentRefusal::NotPng);
    }
    let mut at = 8;
    while at < png_bytes.len() {
        let data_start = at.checked_add(8).ok_or(MomentRefusal::TruncatedChunk)?;
        let header_end = at.checked_add(12).ok_or(MomentRefusal::TruncatedChunk)?;
        if header_end > png_bytes.len() {
            return Err(MomentRefusal::TruncatedChunk);
        }
        let len = u32::from_be_bytes(png_bytes[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = png_bytes[at + 4..data_start].try_into().unwrap();
        let data_end = data_start
            .checked_add(len)
            .ok_or(MomentRefusal::TruncatedChunk)?;
        let end = header_end
            .checked_add(len)
            .ok_or(MomentRefusal::TruncatedChunk)?;
        if end > png_bytes.len() {
            return Err(MomentRefusal::TruncatedChunk);
        }
        let data = &png_bytes[data_start..data_end];
        let stored_crc = u32::from_be_bytes(png_bytes[data_end..end].try_into().unwrap());
        if crc32(&[&kind, data]) != stored_crc {
            return Err(MomentRefusal::CorruptCrc { chunk: kind });
        }
        if kind == CHUNK_TYPE {
            let moment = decode_envelope(data)?;
            if let Some(expected) = expected_identity {
                if moment.identity != expected {
                    return Err(MomentRefusal::IdentityMismatch {
                        expected,
                        found: moment.identity,
                    });
                }
            }
            return Ok(moment);
        }
        if kind == *b"IEND" {
            break;
        }
        at = end;
    }
    Err(MomentRefusal::NoMomentChunk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_game_core::Sim;
    use exact_game_drift::{Args, Drift};

    #[test]
    fn round_trips_live_sim_through_playable_png_with_identical_post_step_hash() {
        let id = Identity {
            logic: 0x1183_0160,
            content: 0x0001,
        };
        let mut sim = Sim::new::<Drift>(Args::default(), 42, id).unwrap();
        sim.step(20);
        let moment = PlayableMoment {
            identity: id,
            tick: sim.tick(),
            save_bytes: sim.save(),
        };
        let rgba = vec![
            80, 160, 90, 255, 80, 160, 90, 255, 40, 90, 50, 255, 40, 90, 50, 255,
        ];
        let png = encode_playable_png(2, 2, &rgba, &moment).unwrap();

        let decoded = decode_playable_png(&png, Some(id)).unwrap();
        assert_eq!(decoded.tick, Tick(20));

        let mut unfrozen = Sim::load::<Drift>(&decoded.save_bytes).unwrap();
        sim.step(30);
        unfrozen.step(30);
        assert_eq!(sim.hash(), unfrozen.hash());
    }

    #[test]
    fn refuses_corrupt_crc_wrong_identity_oversized_and_stripped_png() {
        let id = Identity {
            logic: 11,
            content: 22,
        };
        let moment = PlayableMoment {
            identity: id,
            tick: Tick(5),
            save_bytes: vec![1, 2, 3, 4],
        };
        let mut png = encode_playable_png(1, 1, &[0, 0, 0, 255], &moment).unwrap();

        // Wrong identity refused cleanly.
        let wrong_id = Identity {
            logic: 99,
            content: 22,
        };
        assert!(matches!(
            decode_playable_png(&png, Some(wrong_id)),
            Err(MomentRefusal::IdentityMismatch { .. })
        ));

        // Corrupt a byte inside the exAc chunk payload -> CorruptCrc.
        let exac_pos = png
            .windows(4)
            .position(|w| w == CHUNK_TYPE)
            .expect("exAc present");
        png[exac_pos + 5] ^= 0xff;
        assert_eq!(
            decode_playable_png(&png, Some(id)),
            Err(MomentRefusal::CorruptCrc { chunk: CHUNK_TYPE })
        );

        // Oversized payload refused before allocation.
        let huge = PlayableMoment {
            identity: id,
            tick: Tick(0),
            save_bytes: vec![0; MAX_MOMENT_BYTES],
        };
        assert!(matches!(
            encode_playable_png(1, 1, &[0, 0, 0, 255], &huge),
            Err(MomentRefusal::Oversized { .. })
        ));

        // Plain PNG without exAc chunk -> NoMomentChunk.
        let mut plain = Vec::new();
        plain.extend_from_slice(&PNG_SIG);
        append_chunk(
            &mut plain,
            *b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0],
        );
        append_chunk(&mut plain, *b"IEND", &[]);
        assert_eq!(
            decode_playable_png(&plain, Some(id)),
            Err(MomentRefusal::NoMomentChunk)
        );
    }

    #[test]
    fn refuses_overflowing_chunk_and_envelope_lengths_without_panicking() {
        let id = Identity {
            logic: 1,
            content: 2,
        };
        let moment = PlayableMoment {
            identity: id,
            tick: Tick(0),
            save_bytes: vec![1, 2, 3],
        };

        // 20-byte PNG with chunk length u32::MAX - 7 would overflow `at + 12 + len` on 32-bit usize.
        let mut hostile_chunk = Vec::new();
        hostile_chunk.extend_from_slice(&PNG_SIG);
        hostile_chunk.extend_from_slice(&(u32::MAX - 7).to_be_bytes());
        hostile_chunk.extend_from_slice(&CHUNK_TYPE);
        hostile_chunk.extend_from_slice(&0u32.to_be_bytes());
        assert_eq!(
            decode_playable_png(&hostile_chunk, Some(id)),
            Err(MomentRefusal::TruncatedChunk)
        );
        assert_eq!(
            inject_moment_into_png(&hostile_chunk, &moment),
            Err(MomentRefusal::TruncatedChunk)
        );

        // 34-byte valid-CRC exAc chunk with save_len = u32::MAX would overflow `34 + save_len` on 32-bit usize.
        let mut bad_env = Vec::with_capacity(34);
        bad_env.extend_from_slice(&MOMENT_MAGIC);
        bad_env.extend_from_slice(&MOMENT_VERSION.to_be_bytes());
        bad_env.extend_from_slice(&id.logic.to_be_bytes());
        bad_env.extend_from_slice(&id.content.to_be_bytes());
        bad_env.extend_from_slice(&0u64.to_be_bytes());
        bad_env.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut png = Vec::new();
        png.extend_from_slice(&PNG_SIG);
        append_chunk(&mut png, CHUNK_TYPE, &bad_env);
        append_chunk(&mut png, *b"IEND", &[]);
        assert_eq!(
            decode_playable_png(&png, Some(id)),
            Err(MomentRefusal::TruncatedChunk)
        );
    }
}
