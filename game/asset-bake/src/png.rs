//! A PNG decoder (ISO/IEC 15948) for the files painting programs write: grey,
//! grey with alpha, a palette with transparency, RGB and RGBA, at every depth the
//! standard allows, to straight-alpha `Rgba8Unorm`. Every chunk's checksum is
//! checked, every length against the file, and the pixels' size before any is
//! held. An interlaced file is refused, naming the setting that writes one.

use crate::inflate::zlib;
use crate::{Seed, Seeds};

/// A decoded picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

const CRC: [u32; 256] = crc_table();

pub fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        c = CRC[((c ^ u32::from(*byte)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

fn be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The header's facts: size, depth, colour type.
struct Header {
    width: u32,
    height: u32,
    depth: u8,
    colour: u8,
}

impl Header {
    fn channels(&self) -> u64 {
        [1, 0, 3, 1, 2, 0, 4][self.colour as usize]
    }
}

const NOT_PNG: &str = "is not a PNG file: its first eight bytes are not PNG's signature";

/// The width and height a file's header states, checked as [`decode`] checks
/// them, reading nothing past the header: what a layout is planned from before
/// a pixel is held.
pub fn size(bytes: &[u8], seeds: Seeds) -> Result<[u32; 2], String> {
    if bytes.get(..8) != Some(&SIGNATURE) {
        return Err(NOT_PNG.into());
    }
    match bytes.get(8..33) {
        Some(c) if be(c, 0) == 13 && c[4..8] == *b"IHDR" => {
            if be(c, 21) != crc32(&[&c[4..8], &c[8..21]]) && !seeds.has(Seed::ChecksumsUnchecked) {
                return Err("has a chunk (IHDR) whose checksum is not its data's".into());
            }
            read_header(&c[8..21], seeds).map(|h| [h.width, h.height])
        }
        _ => Err("does not begin with its header (IHDR)".into()),
    }
}

/// Decodes a PNG file, refusing with a sentence what it cannot read.
pub fn decode(bytes: &[u8], seeds: Seeds) -> Result<Image, String> {
    if bytes.get(..8) != Some(&SIGNATURE) {
        return Err(NOT_PNG.into());
    }
    let (mut at, mut header, mut idat) = (8, None, Vec::new());
    let (mut palette, mut alpha, mut key): (Vec<[u8; 3]>, Vec<u8>, Option<Vec<u8>>) =
        (Vec::new(), Vec::new(), None);
    loop {
        if bytes.len() < at + 12 {
            return Err("ends before its last chunk (IEND)".into());
        }
        let len = be(bytes, at) as usize;
        let kind = &bytes[at + 4..at + 8];
        let name = String::from_utf8_lossy(kind).into_owned();
        if len > 0x7fff_ffff || bytes.len() - at - 12 < len {
            return Err(format!(
                "has a chunk ({name}) whose length runs past the end of the file"
            ));
        }
        let data = &bytes[at + 8..at + 8 + len];
        let crc = be(bytes, at + 8 + len);
        if crc != crc32(&[kind, data]) && !seeds.has(Seed::ChecksumsUnchecked) {
            return Err(format!(
                "has a chunk ({name}) whose checksum is not its data's"
            ));
        }
        at += 12 + len;
        match (kind, &header) {
            (b"IHDR", None) => header = Some(read_header(data, seeds)?),
            (_, None) => return Err("does not begin with its header (IHDR)".into()),
            (b"IHDR", Some(_)) => return Err("has two headers (IHDR)".into()),
            (b"PLTE", _) if !len.is_multiple_of(3) || len > 768 || len == 0 => {
                return Err("has a palette (PLTE) that is not whole entries of three bytes".into())
            }
            (b"PLTE", _) => palette = data.chunks(3).map(|c| [c[0], c[1], c[2]]).collect(),
            (b"tRNS", Some(h)) => match h.colour {
                3 => alpha = data.to_vec(),
                0 | 2 if data.len() == 2 * h.channels() as usize => key = Some(data.to_vec()),
                _ => return Err("has transparency (tRNS) its colour type does not allow".into()),
            },
            (b"IDAT", _) => idat.extend_from_slice(data),
            (b"IEND", Some(h)) => return pixels(h, &idat, &palette, &alpha, key, seeds),
            _ if kind[0].is_ascii_uppercase() => {
                return Err(format!(
                    "has a critical chunk ({name}) this decoder does not read"
                ))
            }
            _ => {}
        }
    }
}

fn read_header(data: &[u8], seeds: Seeds) -> Result<Header, String> {
    if data.len() != 13 {
        return Err("has a header (IHDR) that is not 13 bytes".into());
    }
    let h = Header {
        width: be(data, 0),
        height: be(data, 4),
        depth: data[8],
        colour: data[9],
    };
    let depths: &[u8] = match h.colour {
        0 => &[1, 2, 4, 8, 16],
        3 => &[1, 2, 4, 8],
        2 | 4 | 6 => &[8, 16],
        _ => {
            return Err(format!(
                "has colour type {}, which PNG does not define",
                h.colour
            ))
        }
    };
    if !depths.contains(&h.depth) {
        let (d, c) = (h.depth, h.colour);
        return Err(format!(
            "has bit depth {d}, which colour type {c} does not allow"
        ));
    }
    if data[10] != 0 || data[11] != 0 {
        return Err("names a compression or filter method PNG does not define".into());
    }
    if data[12] != 0 {
        return Err(
            "is interlaced; export it with interlacing off (the setting named \"interlaced\", \"Adam7\" or \"progressive\")"
                .into(),
        );
    }
    let zero = h.width == 0 || h.height == 0;
    if zero && !seeds.has(Seed::ZeroDimension) {
        return Err("has a zero width or height".into());
    }
    let size = u64::from(h.width)
        .checked_mul(h.height.into())
        .and_then(|n| n.checked_mul(4));
    if size.is_none_or(|n| n > exact_game_asset::PICTURE_BYTES) {
        let (w, ht) = (h.width, h.height);
        return Err(format!(
            "is {w} by {ht} pixels, more than the 16,384-pixel square a picture may hold"
        ));
    }
    Ok(h)
}

fn pixels(
    h: &Header,
    idat: &[u8],
    palette: &[[u8; 3]],
    alpha: &[u8],
    key: Option<Vec<u8>>,
    seeds: Seeds,
) -> Result<Image, String> {
    if h.colour == 3 && (palette.is_empty() || alpha.len() > palette.len()) {
        return Err("has a palette colour type and no palette, or more alphas than colours".into());
    }
    let bits = h.channels() * u64::from(h.depth);
    let stride = (u64::from(h.width) * bits).div_ceil(8) as usize;
    let size = (stride + 1) * h.height as usize;
    let mut raw = zlib(idat, size, seeds).map_err(|e| format!("cannot be read: {e}"))?;
    let bpp = (bits as usize).div_ceil(8);
    let blank = vec![0u8; stride];
    let mut prior = blank.as_slice();
    let direct = h.colour == 6 && h.depth == 8;
    let mut rgba = Vec::new();
    if !direct {
        rgba.try_reserve_exact(h.width as usize * h.height as usize * 4)
            .map_err(|_| "does not fit in memory".to_string())?;
    }
    let max = (1u32 << h.depth) - 1;
    for row in raw.chunks_exact_mut(stride + 1) {
        let (filter, line) = row.split_first_mut().expect("a row of one byte at least");
        unfilter(*filter, line, prior, bpp)?;
        prior = line;
        if direct {
            continue;
        }
        for x in 0..h.width as usize {
            let sample = |c: usize| -> u32 {
                let i = x * h.channels() as usize + c;
                match h.depth {
                    16 => u32::from(line[2 * i]) << 8 | u32::from(line[2 * i + 1]),
                    8 => line[i].into(),
                    d => {
                        let (bit, d) = (i * d as usize, d as usize);
                        u32::from(line[bit / 8] >> (8 - d - bit % 8)) & max
                    }
                }
            };
            let to8 = |v: u32| match h.depth == 16 && seeds.has(Seed::SixteenTruncated) {
                true => (v >> 8) as u8,
                false => ((v * 255 + max / 2) / max) as u8,
            };
            let n = h.channels() as usize;
            let mut v = [0u32; 4];
            (0..n).for_each(|c| v[c] = sample(c));
            let keyed = key.as_ref().is_some_and(|k| {
                (0..n).all(|c| u32::from(k[2 * c]) << 8 | u32::from(k[2 * c + 1]) == v[c])
            });
            let opaque = 255 * u8::from(!keyed);
            let pixel = match h.colour {
                0 => [to8(v[0]), to8(v[0]), to8(v[0]), opaque],
                4 => [to8(v[0]), to8(v[0]), to8(v[0]), to8(v[1])],
                2 => [to8(v[0]), to8(v[1]), to8(v[2]), opaque],
                6 => [to8(v[0]), to8(v[1]), to8(v[2]), to8(v[3])],
                _ => {
                    let i = v[0] as usize;
                    let [r, g, b] = *palette.get(i).ok_or("names a colour past its palette")?;
                    [r, g, b, *alpha.get(i).unwrap_or(&255)]
                }
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    if direct {
        // RGBA8 already has the output layout apart from each row's filter byte.
        for y in 0..h.height as usize {
            let start = y * (stride + 1) + 1;
            raw.copy_within(start..start + stride, y * stride);
        }
        raw.truncate(h.height as usize * stride);
        raw.shrink_to_fit();
        rgba = raw;
    }
    Ok(Image {
        width: h.width,
        height: h.height,
        rgba,
    })
}

fn unfilter(filter: u8, line: &mut [u8], prior: &[u8], bpp: usize) -> Result<(), String> {
    if filter == 0 {
        return Ok(());
    }
    for i in 0..line.len() {
        let (a, b) = (if i >= bpp { line[i - bpp] } else { 0 }, prior[i]);
        let c = if i >= bpp { prior[i - bpp] } else { 0 };
        let add = match filter {
            1 => a,
            2 => b,
            3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
            4 => paeth(a, b, c),
            f => {
                return Err(format!(
                    "has a row of filter type {f}, which PNG does not define"
                ))
            }
        };
        line[i] = line[i].wrapping_add(add);
    }
    Ok(())
}

pub fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    match (pa <= pb && pa <= pc, pb <= pc) {
        (true, _) => a,
        (false, true) => b,
        (false, false) => c,
    }
}
