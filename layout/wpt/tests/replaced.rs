use crate::input::{related, Files};
use exact_layout::{AspectRatio, LeafMetrics, LeafSizing, LengthValue};

/// Parsed intrinsic geometry for a replaced element (`<img>`, `<canvas>`, `<svg>`).
#[derive(Clone, Debug)]
pub struct ReplacedInfo {
    /// Natural/default content-box width and height in CSS px.
    pub size: [f32; 2],
    /// Whether the element has an intrinsic natural size (false for ratio-only SVG).
    pub has_natural_size: bool,
    /// Natural intrinsic aspect ratio (`w / h`) when present.
    pub ratio: Option<(f64, f64)>,
    /// Presentational HTML/SVG `width`/`height` mapped to CSS `width`/`height` when not overridden by CSS.
    pub presentational_size: [Option<String>; 2],
    /// Presentational `aspect-ratio` hint (HTML `img[width][height]` maps to `auto w / h` at UA hint priority).
    pub presentational_ratio: Option<(f64, f64)>,
}

impl ReplacedInfo {
    pub fn into_leaf(
        &self,
        style: &mut exact_layout::BoxStyle,
        authored_aspect_ratio: Option<&str>,
    ) -> LeafMetrics {
        let vertical = style.writing.mode.is_vertical();
        let [inline_px, block_px] = if vertical {
            [self.size[1], self.size[0]]
        } else {
            self.size
        };
        let mut leaf = LeafMetrics::fixed([
            crate::parity::unit(inline_px),
            crate::parity::unit(block_px),
        ]);
        leaf.has_natural_size = self.has_natural_size;
        let natural = self.ratio.filter(|&(w, h)| w > 0. && h > 0.);
        // `LeafMetrics.ratio` is logical inline / logical block.
        leaf.ratio = natural.map(|(w, h)| if vertical { h / w } else { w / h });

        let ratio_from_host = leaf.ratio.is_some()
            && authored_aspect_ratio.is_none_or(|v| {
                v.split_whitespace().any(|word| word == "auto") || style.aspect_ratio.is_none()
            });
        if ratio_from_host {
            let exact = |v: f64| f64::from(v as f32) == v;
            style.aspect_ratio = natural
                .filter(|&(w, h)| exact(w) && exact(h))
                .map(|(w, h)| AspectRatio::new(w as f32, h as f32));
            style.aspect_ratio_content_box = style.aspect_ratio.is_some();
        } else if style.aspect_ratio.is_none() {
            if let Some((w, h)) = self.presentational_ratio.filter(|&(w, h)| w > 0. && h > 0.) {
                style.aspect_ratio = Some(AspectRatio::new(w as f32, h as f32));
            }
        }
        style.leaf_sizing = LeafSizing::Replaced { ratio_from_host };
        leaf
    }
}

pub fn is_replaced_tag(name: &str) -> bool {
    matches!(name, "img" | "canvas" | "svg")
}

/// Parse non-negative integer attribute (HTML unsigned integer rules for canvas width/height).
fn parse_canvas_dim(val: &str, default: f32) -> Result<f32, String> {
    let s = val.trim();
    if s.is_empty() {
        return Ok(default);
    }
    // HTML non-negative integer parser: optional '+' then ASCII digits.
    let digits = s.strip_prefix('+').unwrap_or(s);
    let end = digits.bytes().take_while(|b| b.is_ascii_digit()).count();
    if end == 0 {
        return Ok(default);
    }
    let n: u32 = digits[..end]
        .parse()
        .map_err(|_| "canvas dimension".to_owned())?;
    if n > 1_000_000 {
        return Err("length out of range".into());
    }
    Ok(n as f32)
}

/// Parse HTML dimension attribute (`img width/height`, `svg width/height`).
/// Returns `Ok(Some(css_value))` for px or `%`, `Ok(None)` when absent, `Err` if unsupported.
fn parse_dimension_attr(val: &str) -> Result<Option<(f32, bool)>, String> {
    let s = val.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let (num_str, is_pct) = if let Some(rest) = s.strip_suffix('%') {
        (rest.trim(), true)
    } else if let Some(rest) = s.strip_suffix("px") {
        (rest.trim(), false)
    } else {
        (s, false)
    };
    let n: f32 = num_str
        .parse()
        .map_err(|_| "replaced dimension attribute".to_owned())?;
    if !n.is_finite() || n < 0. || n > 1_000_000. {
        return Err("length out of range".into());
    }
    Ok(Some((n, is_pct)))
}

/// Parse PNG IHDR dimensions directly from raw PNG bytes.
fn parse_png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Parse GIF logical screen width/height from raw GIF bytes.
fn parse_gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || (&bytes[..6] != b"GIF87a" && &bytes[..6] != b"GIF89a") {
        return None;
    }
    let w = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let h = u16::from_le_bytes(bytes[8..10].try_into().ok()?);
    (w > 0 && h > 0).then_some((u32::from(w), u32::from(h)))
}

fn parse_viewbox(val: &str) -> Option<(f64, f64)> {
    let parts: Vec<f64> = val
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if parts.len() != 4 {
        return None;
    }
    let (w, h) = (parts[2], parts[3]);
    (w.is_finite() && h.is_finite() && w > 0. && h > 0.).then_some((w, h))
}

fn decode_percent(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            vals.push(64u8);
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        vals.push(v);
    }
    if vals.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    for chunk in vals.chunks_exact(4) {
        let (a, b, c, d) = (chunk[0], chunk[1], chunk[2], chunk[3]);
        if a == 64 || b == 64 {
            return None;
        }
        out.push((a << 2) | (b >> 4));
        if c != 64 {
            out.push((b << 4) | (c >> 2));
            if d != 64 {
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

/// Absolute SVG dimensions determine the natural ratio before the viewBox
/// (SVG 2 §8.12). A degenerate pair cannot supply a ratio.
fn svg_ratio(size: Option<[f32; 2]>, view_box: Option<(f64, f64)>) -> Option<(f64, f64)> {
    size.filter(|&[w, h]| w > 0. && h > 0.)
        .map(|[w, h]| (f64::from(w), f64::from(h)))
        .or(view_box)
}

/// Extract natural size/ratio from an SVG document (root `<svg ...>` tag).
fn parse_svg_image(bytes: &[u8]) -> Result<(Option<[f32; 2]>, Option<(f64, f64)>), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "svg encoding".to_owned())?;
    let start = text.find("<svg").ok_or_else(|| "svg image".to_owned())?;
    let rest = &text[start..];
    let end = rest.find('>').ok_or_else(|| "svg image".to_owned())?;
    let tag = &rest[..end];
    let extract_attr = |attr: &str| -> Option<String> {
        for quote in ['"', '\''] {
            let pat = format!("{attr}={quote}");
            if let Some(pos) = tag.find(&pat) {
                let val_start = pos + pat.len();
                let val_end = tag[val_start..].find(quote)?;
                return Some(tag[val_start..val_start + val_end].to_owned());
            }
        }
        None
    };
    let w = extract_attr("width")
        .map(|v| parse_dimension_attr(&v))
        .transpose()?
        .flatten();
    let h = extract_attr("height")
        .map(|v| parse_dimension_attr(&v))
        .transpose()?
        .flatten();
    let vb = extract_attr("viewBox")
        .or_else(|| extract_attr("viewbox"))
        .and_then(|v| parse_viewbox(&v));
    if matches!(w, Some((_, true))) || matches!(h, Some((_, true))) {
        return Err("svg percentage image".into());
    }
    let size = match (w, h) {
        (Some((w, false)), Some((h, false))) => Some([w, h]),
        _ => None,
    };
    Ok((size, svg_ratio(size, vb)))
}

fn resolve_img_data(
    src: &str,
    doc_path: &str,
    files: &Files,
) -> Result<([f32; 2], bool, Option<(f64, f64)>), String> {
    if let Some(rest) = src.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',').ok_or_else(|| "img src".to_owned())?;
        let is_b64 = meta.ends_with(";base64");
        let mime = meta.split(';').next().unwrap_or("").to_ascii_lowercase();
        let bytes = if is_b64 {
            decode_base64(payload).ok_or_else(|| "img data".to_owned())?
        } else {
            decode_percent(payload).ok_or_else(|| "img data".to_owned())?
        };
        return match mime.as_str() {
            "image/png" => {
                let (w, h) = parse_png_size(&bytes).ok_or_else(|| "img png".to_owned())?;
                Ok((
                    [w as f32, h as f32],
                    true,
                    Some((f64::from(w), f64::from(h))),
                ))
            }
            "image/gif" => {
                let (w, h) = parse_gif_size(&bytes).ok_or_else(|| "img gif".to_owned())?;
                Ok((
                    [w as f32, h as f32],
                    true,
                    Some((f64::from(w), f64::from(h))),
                ))
            }
            "image/svg+xml" => {
                let (size, ratio) = parse_svg_image(&bytes)?;
                match size {
                    Some(sz) => Ok((sz, true, ratio)),
                    None if ratio.is_some() => Ok(([300., 150.], false, ratio)),
                    None => Ok(([300., 150.], false, None)),
                }
            }
            _ => Err("img data mime".into()),
        };
    }
    let bytes = related(files, doc_path, src).ok_or_else(|| "img src".to_owned())?;
    if let Some((w, h)) = parse_png_size(bytes) {
        return Ok((
            [w as f32, h as f32],
            true,
            Some((f64::from(w), f64::from(h))),
        ));
    }
    if let Some((w, h)) = parse_gif_size(bytes) {
        return Ok((
            [w as f32, h as f32],
            true,
            Some((f64::from(w), f64::from(h))),
        ));
    }
    if src.ends_with(".svg") {
        let (size, ratio) = parse_svg_image(bytes)?;
        return match size {
            Some(sz) => Ok((sz, true, ratio)),
            None => Ok(([300., 150.], false, ratio)),
        };
    }
    Err("img format".into())
}

pub fn resolve_replaced(
    name: &str,
    attrs: &std::collections::BTreeMap<String, String>,
    doc_path: &str,
    files: &Files,
) -> Result<ReplacedInfo, String> {
    match name {
        "canvas" => {
            let w = match attrs.get("width") {
                Some(v) => parse_canvas_dim(v, 300.)?,
                None => 300.,
            };
            let h = match attrs.get("height") {
                Some(v) => parse_canvas_dim(v, 150.)?,
                None => 150.,
            };
            let ratio = (w > 0. && h > 0.).then_some((f64::from(w), f64::from(h)));
            Ok(ReplacedInfo {
                size: [w, h],
                has_natural_size: true,
                ratio,
                presentational_size: [None, None],
                presentational_ratio: None,
            })
        }
        "img" => {
            let src = attrs
                .get("src")
                .map(String::as_str)
                .filter(|s| !s.is_empty());
            let attr_w = attrs
                .get("width")
                .map(|v| parse_dimension_attr(v))
                .transpose()?
                .flatten();
            let attr_h = attrs
                .get("height")
                .map(|v| parse_dimension_attr(v))
                .transpose()?
                .flatten();
            let presentational_size = [
                attr_w.map(|(n, pct)| {
                    if pct {
                        format!("{n}%")
                    } else {
                        format!("{n}px")
                    }
                }),
                attr_h.map(|(n, pct)| {
                    if pct {
                        format!("{n}%")
                    } else {
                        format!("{n}px")
                    }
                }),
            ];
            let presentational_ratio = match (attr_w, attr_h) {
                (Some((w, false)), Some((h, false))) if w > 0. && h > 0. => {
                    Some((f64::from(w), f64::from(h)))
                }
                _ => None,
            };
            if let Some(src) = src {
                let (size, has_natural_size, ratio) = resolve_img_data(src, doc_path, files)?;
                Ok(ReplacedInfo {
                    size,
                    has_natural_size,
                    ratio,
                    presentational_size,
                    presentational_ratio,
                })
            } else {
                // Broken/sourceless `<img>` only admitted if explicit non-percentage width and height attrs exist.
                match (attr_w, attr_h) {
                    (Some((w, false)), Some((h, false))) => Ok(ReplacedInfo {
                        size: [w, h],
                        has_natural_size: true,
                        ratio: (w > 0. && h > 0.).then_some((f64::from(w), f64::from(h))),
                        presentational_size,
                        presentational_ratio,
                    }),
                    _ => Err("img src".into()),
                }
            }
        }
        "svg" => {
            let attr_w = attrs
                .get("width")
                .map(|v| parse_dimension_attr(v))
                .transpose()?
                .flatten();
            let attr_h = attrs
                .get("height")
                .map(|v| parse_dimension_attr(v))
                .transpose()?
                .flatten();
            let vb = attrs
                .get("viewbox")
                .or_else(|| attrs.get("viewBox"))
                .map(|v| parse_viewbox(v).ok_or_else(|| "svg viewBox".to_owned()))
                .transpose()?;
            let presentational_size = [
                attr_w.map(|(n, pct)| {
                    if pct {
                        format!("{n}%")
                    } else {
                        format!("{n}px")
                    }
                }),
                attr_h.map(|(n, pct)| {
                    if pct {
                        format!("{n}%")
                    } else {
                        format!("{n}px")
                    }
                }),
            ];
            // Inline `<svg>` intrinsic sizing (CSS Images 3 §5.3 / SVG 2):
            // - width & height attributes are presentation attributes mapped to CSS width/height.
            // - An SVG with viewBox and no px intrinsic dimensions has an intrinsic ratio and NO intrinsic size.
            // - An SVG with no viewBox and no px dimensions has default object size 300x150 and no intrinsic ratio.
            let (size, has_natural_size, ratio) = match (attr_w, attr_h, vb) {
                (Some((w, false)), Some((h, false)), _) => {
                    ([w, h], true, svg_ratio(Some([w, h]), vb))
                }
                (Some((w, false)), None, Some((vw, vh))) => {
                    ([w, (f64::from(w) * vh / vw) as f32], true, Some((vw, vh)))
                }
                (None, Some((h, false)), Some((vw, vh))) => {
                    ([(f64::from(h) * vw / vh) as f32, h], true, Some((vw, vh)))
                }
                (None, None, Some((vw, vh))) => ([300., 150.], false, Some((vw, vh))),
                (None, None, None) => ([300., 150.], false, None),
                _ => return Err("svg sizing".into()),
            };
            Ok(ReplacedInfo {
                size,
                has_natural_size,
                ratio,
                presentational_size,
                presentational_ratio: None,
            })
        }
        _ => Err(format!("element {name}")),
    }
}

/// Whether `size` has any explicit CSS declaration overriding the presentational attribute.
pub fn has_authored_size(rules: &std::collections::BTreeMap<String, String>, prop: &str) -> bool {
    rules.contains_key(prop)
}

/// Check if an inline SVG contains unsupported inner children.
/// Empty SVGs and SVGs with simple paint-only shape children (`rect`, `circle`, etc.)
/// don't affect the outer replaced box size.
pub fn allowed_svg_child(name: &str) -> bool {
    matches!(
        name,
        "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "path"
            | "g"
            | "defs"
            | "title"
            | "desc"
    )
}

#[allow(dead_code)]
fn _check_imports(_: LengthValue) {}
