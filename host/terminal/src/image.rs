//! Images in terminal cells (LLP 1101 / LLP 1211): PNG decoded once, drawn via
//! kitty graphics protocol, iTerm2 inline images, or Unicode half-blocks (`▀`).
//!
//! Adapted from `exact2/host/terminal/src/image.rs` (commit `c789d844475fdefb1223ad495f445928167cf934`).

use crate::grid::Rgb;
#[cfg(feature = "png-images")]
use base64::Engine as _;
use exact_core_engine::TerminalCompanion;
use std::collections::HashMap;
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
        let i = ((y.min(self.height - 1) * self.width + x.min(self.width - 1)) * 4) as usize;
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

#[cfg(feature = "png-images")]
fn decode_png(path: &str) -> Option<Decoded> {
    let png = std::fs::read(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (width, height) = (info.width, info.height);
    let pixels = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return None,
    };
    (width > 0 && height > 0).then_some(Decoded {
        width,
        height,
        rgba,
        png,
    })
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

/// Cache of decoded images keyed by file path and mapped by scene node ID.
#[derive(Default)]
pub struct Images {
    by_path: HashMap<String, Option<Decoded>>,
    by_node: HashMap<u32, String>,
}

impl Images {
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
        for (&node, meta) in &companion.nodes {
            if let Some(src) = meta.image_source.as_ref().filter(|s| !s.is_empty()) {
                self.by_node.insert(node, src.clone());
                if let Some(decoded) = live(src) {
                    self.by_path.insert(src.clone(), Some(decoded));
                } else {
                    self.by_path
                        .entry(src.clone())
                        .or_insert_with(|| decode_png(src));
                }
            }
        }
    }

    /// Refresh any currently mounted image nodes whose `live` provider yields a new frame.
    pub fn refresh_live(&mut self, mut live: impl FnMut(&str) -> Option<Decoded>) -> bool {
        let mut changed = false;
        let srcs: Vec<String> = self.by_node.values().cloned().collect();
        for src in srcs {
            if let Some(decoded) = live(&src) {
                self.by_path.insert(src, Some(decoded));
                changed = true;
            }
        }
        changed
    }

    pub fn get(&self, node: u32) -> Option<&Decoded> {
        let path = self.by_node.get(&node)?;
        self.by_path.get(path)?.as_ref()
    }
}
