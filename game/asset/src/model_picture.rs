//! A model picture's mip chain (LLP 1183.007 L7): `EXAR`, kind 6, version 1
//! (RGBA8) or version 2 (block-compressed encoding in byte 8), class (0, 1, 2),
//! sRGB (0 or 1), zero padding to byte 16, then mip levels from the class's
//! square down to one pixel with no row padding.

use crate::Refused;

pub const CLASSES: [u32; 3] = [256, 512, 1024];

/// Pixel or block encoding carried in a model picture's mip chain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Encoding {
    /// Uncompressed 8-bit RGBA (`4` bytes per texel).
    #[default]
    Rgba8 = 0,
    /// ASTC 4x4 LDR (`16` bytes per 4x4 block; `4x` smaller than RGBA8).
    Astc4x4 = 1,
    /// ASTC 8x8 LDR (`16` bytes per 8x8 block; `16x` smaller than RGBA8).
    Astc8x8 = 2,
    /// BC7 RGBA (`16` bytes per 4x4 block; `4x` smaller than RGBA8).
    Bc7 = 3,
}

impl Encoding {
    pub const fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Rgba8),
            1 => Some(Self::Astc4x4),
            2 => Some(Self::Astc8x8),
            3 => Some(Self::Bc7),
            _ => None,
        }
    }

    pub const fn block_size(self) -> u32 {
        match self {
            Self::Rgba8 => 1,
            Self::Astc4x4 | Self::Bc7 => 4,
            Self::Astc8x8 => 8,
        }
    }

    pub const fn bytes_per_block(self) -> u32 {
        match self {
            Self::Rgba8 => 4,
            Self::Astc4x4 | Self::Astc8x8 | Self::Bc7 => 16,
        }
    }

    pub const fn level_bytes(self, side: u32) -> usize {
        let blocks = side.div_ceil(self.block_size()) as usize;
        blocks * blocks * self.bytes_per_block() as usize
    }

    pub const fn chain_bytes(self, size: u32) -> usize {
        let mut total = 0usize;
        let mut side = size;
        while side > 0 {
            total += self.level_bytes(side);
            side >>= 1;
        }
        total
    }
}

/// A checked chain borrowing its levels, with no allocation on opening.
pub struct Mips<'a> {
    bytes: &'a [u8],
    pub size: u32,
    pub srgb: bool,
    pub encoding: Encoding,
}

impl<'a> Mips<'a> {
    /// Refuses wrong headers, classes and lengths before exposing a level.
    pub fn read(bytes: &'a [u8]) -> Result<Self, Refused> {
        if bytes.len() < 16 {
            return Err(Refused::Short);
        }
        if &bytes[..4] != b"EXAR" {
            return Err(Refused::Magic);
        }
        if bytes[4] != 6 {
            return Err(Refused::Kind);
        }
        let encoding = match bytes[5] {
            1 => {
                if bytes[8..16] != [0; 8] {
                    return Err(Refused::Field);
                }
                Encoding::Rgba8
            }
            2 => {
                if bytes[9..16] != [0; 7] {
                    return Err(Refused::Field);
                }
                Encoding::from_byte(bytes[8]).ok_or(Refused::Field)?
            }
            _ => return Err(Refused::Version),
        };
        let size = *CLASSES.get(bytes[6] as usize).ok_or(Refused::Field)?;
        if bytes[7] > 1 {
            return Err(Refused::Field);
        }
        if bytes.len() != 16 + encoding.chain_bytes(size) {
            return Err(Refused::Length);
        }
        Ok(Self {
            bytes,
            size,
            srgb: bytes[7] != 0,
            encoding,
        })
    }

    pub fn levels(&self) -> u32 {
        u32::BITS - self.size.leading_zeros()
    }

    /// The square side and tightly packed bytes of a mip, or none past it.
    pub fn level(&self, mip: u32) -> Option<(u32, &'a [u8])> {
        if mip >= self.levels() {
            return None;
        }
        let mut at = 16usize;
        for l in 0..mip {
            at += self.encoding.level_bytes(self.size >> l);
        }
        let side = self.size >> mip;
        let len = self.encoding.level_bytes(side);
        Some((side, &self.bytes[at..at + len]))
    }
}

/// Writes a version-1 RGBA8 header once and validates the concatenated mip levels.
pub fn write(size: u32, srgb: bool, levels: &[u8]) -> Result<Vec<u8>, Refused> {
    write_encoded(size, srgb, Encoding::Rgba8, levels)
}

/// Writes an RGBA8 (version 1) or compressed (version 2) mip chain after validating its length.
pub fn write_encoded(
    size: u32,
    srgb: bool,
    encoding: Encoding,
    levels: &[u8],
) -> Result<Vec<u8>, Refused> {
    let class = CLASSES
        .iter()
        .position(|v| *v == size)
        .ok_or(Refused::Field)?;
    let expected = encoding.chain_bytes(size);
    if levels.len() != expected {
        return Err(Refused::Length);
    }
    let mut out = Vec::with_capacity(16 + expected);
    out.extend(b"EXAR");
    let version = if encoding == Encoding::Rgba8 { 1 } else { 2 };
    out.extend([6, version, class as u8, u8::from(srgb)]);
    out.extend([encoding as u8, 0, 0, 0, 0, 0, 0, 0]);
    out.extend(levels);
    Ok(out)
}
