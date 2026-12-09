//! Images in terminal cells (LLP 1101 / LLP 1211): PNG decoded once, drawn via
//! kitty graphics protocol, iTerm2 inline images, or Unicode half-blocks (`▀`).
//!
//! Adapted from `exact2/host/terminal/src/image.rs` (commit `c789d844475fdefb1223ad495f445928167cf934`).

use crate::grid::Rgb;
#[cfg(feature = "png-images")]
use base64::Engine as _;
use exact_core_engine::TerminalCompanion;
use std::collections::{HashMap, HashSet};
#[cfg(feature = "png-images")]
use std::fmt::Write as _;

/// One decoded PNG image.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub png: Vec<u8>,
}

impl Decoded {
    /// Colour at `(x, y)` composited over black.
    pub fn at(&self, x: u32, y: u32) -> Rgb {
        let x = x.min(self.width - 1) as usize;
        let y = y.min(self.height - 1) as usize;
        let i = (y * self.width as usize + x) * 4;
        let a = self.rgba[i + 3] as u32;
        let c = |v: u8| ((v as u32 * a) / 255) as u8;
        Rgb(c(self.rgba[i]), c(self.rgba[i + 1]), c(self.rgba[i + 2]))
    }

    /// Sample into `cols × rows` half-block cells: `(top_rgb, bottom_rgb)`.
    pub fn half_blocks(&self, cols: usize, rows: usize) -> Vec<Vec<(Rgb, Rgb)>> {
        let (w, h) = (self.width as f32, self.height as f32);
        let sample = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let (xa, xb) = (x0 as u32, (x1.ceil() as u32).max(x0 as u32 + 1));
            let (ya, yb) = (y0 as u32, (y1.ceil() as u32).max(y0 as u32 + 1));
            let step = ((xb - xa).max(yb - ya) / 4).max(1);
            for y in (ya..yb).step_by(step as usize) {
                for x in (xa..xb).step_by(step as usize) {
                    let Rgb(pr, pg, pb) = self.at(x, y);
                    (r, g, b, n) = (r + pr as u32, g + pg as u32, b + pb as u32, n + 1);
                }
            }
            let n = n.max(1);
            Rgb((r / n) as u8, (g / n) as u8, (b / n) as u8)
        };
        (0..rows)
            .map(|row| {
                (0..cols)
                    .map(|col| {
                        let x0 = col as f32 * w / cols as f32;
                        let x1 = (col + 1) as f32 * w / cols as f32;
                        let y0 = (row * 2) as f32 * h / (rows * 2) as f32;
                        let ym = (row * 2 + 1) as f32 * h / (rows * 2) as f32;
                        let y1 = (row * 2 + 2) as f32 * h / (rows * 2) as f32;
                        (sample(x0, y0, x1, ym), sample(x0, ym, x1, y1))
                    })
                    .collect()
            })
            .collect()
    }
}

/// Most pixels decoded for one image.
const MAX_SOURCE_PIXELS: u64 = 64 * 1024 * 1024;
/// Most bytes allocated for one decoded frame.
const MAX_DECODED_BYTES: usize = (MAX_SOURCE_PIXELS as usize) * 4;
/// Byte budget for cached images; above it, the least recently used source
/// no node shows is evicted.
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
/// Entry cap for the cache.
const MAX_CACHE_ENTRIES: usize = 256;
/// Most bytes read from one PNG file.
#[cfg(feature = "png-images")]
const MAX_PNG_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// A PNG's signature and IHDR chunk: length, type, 13 bytes of data, CRC.
#[cfg(feature = "png-images")]
const PNG_HEAD_BYTES: usize = 8 + 4 + 4 + 13 + 4;

#[cfg(feature = "png-images")]
fn decode_png(path: &str) -> Option<Decoded> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    decode_png_bytes(read_png(&mut file, len)?)
}

/// The bytes of a PNG `len` bytes long, or `None`. Nothing is read past
/// `MAX_PNG_FILE_BYTES`, and the rest of the file is read only once the
/// signature and IHDR, read first, are admitted.
#[cfg(feature = "png-images")]
fn read_png(file: &mut dyn std::io::Read, len: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    if len > MAX_PNG_FILE_BYTES || len < PNG_HEAD_BYTES as u64 {
        return None;
    }
    let mut png = vec![0; PNG_HEAD_BYTES];
    file.read_exact(&mut png).ok()?;
    admitted_header(&png)?;
    file.take(MAX_PNG_FILE_BYTES + 1 - PNG_HEAD_BYTES as u64)
        .read_to_end(&mut png)
        .ok()?;
    (png.len() as u64 <= MAX_PNG_FILE_BYTES).then_some(png)
}

/// `png` decoded, or `None`. Its IHDR's width and height are checked against
/// `MAX_SOURCE_PIXELS` before the decoder allocates anything, so a header
/// that claims a huge image costs nothing.
#[cfg(feature = "png-images")]
fn decode_png_bytes(png: Vec<u8>) -> Option<Decoded> {
    admitted_header(&png)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let header = reader.info();
    if !within_pixels(header.width, header.height) {
        return None;
    }
    let out_len = reader.output_buffer_size()?;
    if out_len > MAX_DECODED_BYTES {
        return None;
    }
    let mut buf = vec![0; out_len];
    let info = reader.next_frame(&mut buf).ok()?;
    let (width, height) = (info.width, info.height);
    if !within_pixels(width, height) {
        return None;
    }
    let len = info.buffer_size();
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => {
            buf.truncate(len);
            buf
        }
        png::ColorType::Rgb => buf[..len]
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf[..len].iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf[..len]
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return None,
    };
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    (rgba.len() == expected).then_some(Decoded {
        width,
        height,
        rgba,
        png,
    })
}

/// The width and height a PNG's IHDR declares, if its signature and IHDR
/// lead it and the image is within `MAX_SOURCE_PIXELS`.
#[cfg(feature = "png-images")]
fn admitted_header(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < PNG_HEAD_BYTES
        || &png[..8] != b"\x89PNG\r\n\x1a\n"
        || u32::from_be_bytes(png[8..12].try_into().ok()?) != 13
        || &png[12..16] != b"IHDR"
    {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    within_pixels(width, height).then_some((width, height))
}

/// Whether a `width × height` image is nonempty and within `MAX_SOURCE_PIXELS`.
#[cfg(feature = "png-images")]
fn within_pixels(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_SOURCE_PIXELS
}

#[cfg(not(feature = "png-images"))]
fn decode_png(_path: &str) -> Option<Decoded> {
    None
}

/// Terminal image output protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Kitty,
    Iterm,
    Blocks,
}

impl Protocol {
    pub fn detect() -> Protocol {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        match env("EXACT_TERM_IMAGES").as_str() {
            "kitty" => return Protocol::Kitty,
            "iterm" => return Protocol::Iterm,
            "blocks" => return Protocol::Blocks,
            _ => {}
        }
        if !env("TMUX").is_empty() {
            return Protocol::Blocks;
        }
        let term = env("TERM");
        let prog = env("TERM_PROGRAM");
        if term.contains("kitty") || prog == "ghostty" || prog == "WezTerm" {
            Protocol::Kitty
        } else if prog == "iTerm.app" {
            Protocol::Iterm
        } else {
            Protocol::Blocks
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Protocol::Kitty => "kitty",
            Protocol::Iterm => "iterm",
            Protocol::Blocks => "blocks",
        }
    }

    #[cfg(feature = "png-images")]
    pub fn write(self, out: &mut String, decoded: &Decoded, cols: usize, rows: usize) {
        if decoded.png.is_empty() {
            return;
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(&decoded.png);
        match self {
            Protocol::Kitty => {
                const CHUNK: usize = 4096;
                let chunks: Vec<&str> = encoded
                    .as_bytes()
                    .chunks(CHUNK)
                    .map(|c| std::str::from_utf8(c).unwrap_or_default())
                    .collect();
                for (i, chunk) in chunks.iter().enumerate() {
                    let more = usize::from(i + 1 < chunks.len());
                    if i == 0 {
                        let _ = write!(
                            out,
                            "\x1b_Ga=T,f=100,c={cols},r={rows},C=1,m={more};{chunk}\x1b\\"
                        );
                    } else {
                        let _ = write!(out, "\x1b_Gm={more};{chunk}\x1b\\");
                    }
                }
            }
            Protocol::Iterm => {
                let _ = write!(
                    out,
                    "\x1b]1337;File=inline=1;width={cols};height={rows};preserveAspectRatio=1:{encoded}\x07"
                );
            }
            Protocol::Blocks => {}
        }
    }

    #[cfg(not(feature = "png-images"))]
    pub fn write(self, _out: &mut String, _decoded: &Decoded, _cols: usize, _rows: usize) {}
}

/// One cached source: its picture, or `None` where it did not decode.
struct Cached {
    decoded: Option<Decoded>,
    bytes: usize,
    last_used: u64,
}

/// Cache of decoded images keyed by file path and mapped by scene node ID,
/// bounded by bytes and entries: above either, the least recently used
/// sources that no node shows are evicted. A source that did not decode is
/// kept only while a node shows it.
pub struct Images {
    by_path: HashMap<String, Cached>,
    by_node: HashMap<u32, String>,
    cached_bytes: usize,
    tick: u64,
    byte_limit: usize,
    entry_limit: usize,
    /// Entries `evict` has visited, for the cost check.
    #[cfg(test)]
    visited: usize,
}

impl Default for Images {
    fn default() -> Self {
        Self::with_limits(MAX_CACHE_BYTES, MAX_CACHE_ENTRIES)
    }
}

impl Images {
    /// An empty cache holding at most `byte_limit` bytes and `entry_limit`
    /// sources beyond those mounted nodes show.
    fn with_limits(byte_limit: usize, entry_limit: usize) -> Self {
        Images {
            by_path: HashMap::new(),
            by_node: HashMap::new(),
            cached_bytes: 0,
            tick: 0,
            byte_limit,
            entry_limit,
            #[cfg(test)]
            visited: 0,
        }
    }

    /// Bytes and sources cached now.
    #[cfg(test)]
    fn cached(&self) -> (usize, usize) {
        (self.cached_bytes, self.by_path.len())
    }

    fn record(&mut self, src: String, decoded: Option<Decoded>) {
        let bytes = src.len() + decoded.as_ref().map_or(0, |d| d.rgba.len() + d.png.len());
        self.cached_bytes = self.cached_bytes.saturating_add(bytes);
        let entry = Cached {
            decoded,
            bytes,
            last_used: self.tick,
        };
        if let Some(old) = self.by_path.insert(src, entry) {
            self.cached_bytes = self.cached_bytes.saturating_sub(old.bytes);
        }
    }

    /// Drops every source no node shows that did not decode (when `prune_failed`
    /// is set on a mount change), then the least recently used sources no node
    /// shows until within both limits: one pass and one sort, O(E log E).
    fn evict(&mut self, prune_failed: bool) {
        if !prune_failed
            && self.cached_bytes <= self.byte_limit
            && self.by_path.len() <= self.entry_limit
        {
            return;
        }
        let shown: HashSet<&str> = self.by_node.values().map(String::as_str).collect();
        if prune_failed {
            #[cfg(test)]
            {
                self.visited += self.by_path.len();
            }
            let mut freed = 0;
            self.by_path.retain(|src, entry| {
                let keep = entry.decoded.is_some() || shown.contains(src.as_str());
                freed += if keep { 0 } else { entry.bytes };
                keep
            });
            self.cached_bytes = self.cached_bytes.saturating_sub(freed);
            if self.cached_bytes <= self.byte_limit && self.by_path.len() <= self.entry_limit {
                return;
            }
        }
        let mut unshown: Vec<(u64, &String)> = (self.by_path.iter())
            .filter(|(src, _)| !shown.contains(src.as_str()))
            .map(|(src, entry)| (entry.last_used, src))
            .collect();
        unshown.sort_unstable();
        let (mut bytes, mut entries, mut victims) = (self.cached_bytes, self.by_path.len(), 0);
        for (_, src) in &unshown {
            if bytes <= self.byte_limit && entries <= self.entry_limit {
                break;
            }
            bytes = bytes.saturating_sub(self.by_path[*src].bytes);
            (entries, victims) = (entries - 1, victims + 1);
        }
        let victims: Vec<String> = unshown[..victims]
            .iter()
            .map(|(_, s)| (*s).clone())
            .collect();
        #[cfg(test)]
        {
            self.visited += unshown.len();
        }
        for victim in victims {
            if let Some(old) = self.by_path.remove(&victim) {
                self.cached_bytes = self.cached_bytes.saturating_sub(old.bytes);
            }
        }
    }

    pub fn load_companion(&mut self, companion: &TerminalCompanion) {
        self.load_companion_with(companion, |_| None);
    }

    /// Populate node images from `companion`, giving `live` first chance to supply an
    /// in-memory RGBA frame (e.g. `live://...`) without disk I/O or PNG encoding.
    pub fn load_companion_with(
        &mut self,
        companion: &TerminalCompanion,
        mut live: impl FnMut(&str) -> Option<Decoded>,
    ) {
        self.by_node.clear();
        self.tick = self.tick.saturating_add(1);
        for (&node, meta) in &companion.nodes {
            if let Some(src) = meta.image_source.as_ref().filter(|s| !s.is_empty()) {
                self.by_node.insert(node, src.clone());
                if let Some(decoded) = live(src) {
                    self.record(src.clone(), Some(decoded));
                } else if let Some(entry) = self.by_path.get_mut(src) {
                    entry.last_used = self.tick;
                } else {
                    self.record(src.clone(), decode_png(src));
                }
            }
        }
        self.evict(true);
    }

    /// Refresh any currently mounted image nodes whose `live` provider yields a new frame.
    pub fn refresh_live(&mut self, mut live: impl FnMut(&str) -> Option<Decoded>) -> bool {
        let mut changed = false;
        self.tick = self.tick.saturating_add(1);
        let srcs: HashSet<String> = self.by_node.values().cloned().collect();
        for src in srcs {
            if let Some(decoded) = live(&src) {
                self.record(src, Some(decoded));
                changed = true;
            }
        }
        if changed {
            self.evict(false);
        }
        changed
    }

    pub fn get(&self, node: u32) -> Option<&Decoded> {
        let path = self.by_node.get(&node)?;
        self.by_path.get(path)?.decoded.as_ref()
    }
}

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;
