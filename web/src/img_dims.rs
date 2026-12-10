//! Build-time intrinsic `<img>` dimension decoding and geometry-preserving axis policy.
use crate::plan::Plan;
use exact_kernel_style::{PropId, StyleId};
use exact_plan::{BindingKind, NodesId};

const MAX_DIM: u32 = 65_535;
const SVG_HEADER_SCAN_LIMIT: usize = 8_192;

pub(crate) struct ImgPolicy {
    pub(crate) dims: (u32, u32),
    pub(crate) auto_css: &'static str,
}

fn valid(w: u32, h: u32) -> Option<(u32, u32)> {
    ((1..=MAX_DIM).contains(&w) && (1..=MAX_DIM).contains(&h)).then_some((w, h))
}

/// Decode intrinsic positive integer pixel dimensions `(width, height)` from a local
/// PNG, JPEG, GIF, WebP, or explicit-px SVG header. Fails open to `None`.
pub(crate) fn decode(bytes: &[u8]) -> Option<(u32, u32)> {
    decode_png(bytes)
        .or_else(|| decode_jpeg(bytes))
        .or_else(|| decode_gif(bytes))
        .or_else(|| decode_webp(bytes))
        .or_else(|| decode_svg_explicit_px(bytes))
}

fn decode_png(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    valid(w, h)
}

fn decode_gif(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || (&bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a") {
        return None;
    }
    let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    valid(w, h)
}

fn decode_webp(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 25 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8 " => {
            if bytes.len() < 30
                || (bytes[20] & 1) != 0
                || bytes[23] != 0x9d
                || bytes[24] != 0x01
                || bytes[25] != 0x2a
            {
                return None;
            }
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
            valid(w, h)
        }
        b"VP8L" => {
            if bytes[20] != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            valid(w, h)
        }
        b"VP8X" => {
            if bytes.len() < 30 {
                return None;
            }
            let w = 1 + (bytes[24] as u32 | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16));
            let h = 1 + (bytes[27] as u32 | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16));
            valid(w, h)
        }
        _ => None,
    }
}

fn decode_jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut i = 2;
    while i < bytes.len() {
        if bytes[i] != 0xff {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0x00 | 0x01 | 0xd0..=0xd8) {
            continue;
        }
        if matches!(marker, 0xd9 | 0xda) {
            return None;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if len < 2 || i + len > bytes.len() {
            return None;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if len < 7 {
                return None;
            }
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return valid(w, h);
        }
        i += len;
    }
    None
}

/// Strictly decode `<svg ...>` only when both explicit positive numeric unitless or `px`
/// `width` AND `height` attributes exist. Ignores `viewBox`, `%`, `em`, and missing sizes.
fn decode_svg_explicit_px(bytes: &[u8]) -> Option<(u32, u32)> {
    let head_len = bytes.len().min(SVG_HEADER_SCAN_LIMIT);
    let head = std::str::from_utf8(&bytes[..head_len])
        .or_else(|e| std::str::from_utf8(&bytes[..e.valid_up_to()]))
        .ok()?;
    let text = head.strip_prefix('\u{feff}').unwrap_or(head);
    let tag = find_svg_open_tag(text)?;
    let (mut width, mut height) = (None, None);
    let mut rest = tag;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            break;
        }
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/' || c == '>')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let Some(after_eq) = rest.strip_prefix('=') else {
            continue;
        };
        rest = after_eq.trim_start();
        let (val, next) = if let Some(q) = rest
            .as_bytes()
            .first()
            .copied()
            .filter(|&b| b == b'"' || b == b'\'')
        {
            let inner = &rest[1..];
            let end = inner.find(q as char)?;
            (&inner[..end], &inner[end + 1..])
        } else {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        rest = next;
        if name.eq_ignore_ascii_case("width") {
            width = Some(parse_svg_px(val)?);
        } else if name.eq_ignore_ascii_case("height") {
            height = Some(parse_svg_px(val)?);
        }
    }
    valid(width?, height?)
}

fn find_svg_open_tag(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = text[i..].find('<') else {
            return None;
        };
        i += rel;
        let rem = &text[i..];
        if rem.starts_with("<!--") {
            i += rem.find("-->")? + 3;
            continue;
        }
        if rem.starts_with("<?") {
            i += rem.find("?>")? + 2;
            continue;
        }
        if rem.starts_with("<!") {
            i += rem.find('>')? + 1;
            continue;
        }
        if rem.len() >= 5
            && rem[1..4].eq_ignore_ascii_case("svg")
            && rem.as_bytes()[4].is_ascii_whitespace()
        {
            let body = &rem[5..];
            let mut quote: Option<u8> = None;
            for (idx, b) in body.bytes().enumerate() {
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(&body[..idx]);
                }
            }
            return None;
        }
        return None;
    }
    None
}

fn parse_svg_px(raw: &str) -> Option<u32> {
    let s = raw.trim();
    let num = if s.len() >= 2 && s[s.len() - 2..].eq_ignore_ascii_case("px") {
        s[..s.len() - 2].trim_end()
    } else {
        s
    };
    if num.is_empty() || num.starts_with('-') || num.starts_with('+') {
        return None;
    }
    if !num.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let v: f64 = num.parse().ok()?;
    let rounded = v.round();
    if !v.is_finite() || v <= 0.0 || rounded < 1.0 || rounded > MAX_DIM as f64 {
        return None;
    }
    if (v - rounded).abs() > 1e-6 {
        return None;
    }
    Some(rounded as u32)
}

/// Resolve geometry-preserving intrinsic `<img>` dimensions and single-axis `auto` CSS
/// for a static local `assets/*` image node. Returns `None` when the image is non-`<img>`,
/// dynamic, lacks decoded dimensions, or has dynamic sizing styles.
pub(crate) fn resolve(plan: &Plan, site: usize, tag: &str) -> Option<ImgPolicy> {
    if tag != "img" || plan.facts.asset_dims.is_empty() {
        return None;
    }
    let node = plan.node(NodesId(site as u32));
    let src_binding = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == BindingKind::Prop && b.id == PropId::ImageSource as u16)?;
    let Ok(crate::lowering::Body {
        value: crate::lowering::Expr::Text(source),
        ..
    }) = crate::lowering::lower(plan, src_binding.expr)
    else {
        return None;
    };
    if source.starts_with("//") {
        return None;
    }
    let name = source
        .trim_start_matches('/')
        .split(['?', '#'])
        .next()
        .unwrap();
    let dims = *plan.facts.asset_dims.get(name)?;

    let (mut has_w, mut has_h, mut has_w_bound, mut has_h_bound, mut has_ratio) =
        (false, false, false, false, false);
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Style {
            continue;
        }
        let Some(sid) = StyleId::from_bit(b.id as u32) else {
            continue;
        };
        if !matches!(
            sid,
            StyleId::Width
                | StyleId::Height
                | StyleId::MinWidth
                | StyleId::MaxWidth
                | StyleId::MinHeight
                | StyleId::MaxHeight
                | StyleId::AspectRatio
        ) {
            continue;
        }
        if !exact_plan::bytecode::is_literal(plan, plan.code(b.expr)) {
            return None;
        }
        match sid {
            StyleId::Width => has_w = true,
            StyleId::Height => has_h = true,
            StyleId::MinWidth | StyleId::MaxWidth => has_w_bound = true,
            StyleId::MinHeight | StyleId::MaxHeight => has_h_bound = true,
            StyleId::AspectRatio => has_ratio = true,
            _ => {}
        }
    }
    let need_h_auto = (has_w || has_w_bound || (has_ratio && !has_h)) && !has_h;
    let need_w_auto = (has_h || has_h_bound) && !has_w;
    let auto_css = match (need_w_auto, need_h_auto) {
        (true, true) => "width:auto;height:auto;",
        (false, true) => "height:auto;",
        (true, false) => "width:auto;",
        (false, false) => "",
    };
    Some(ImgPolicy { dims, auto_css })
}

pub(crate) fn auto_css(plan: &Plan, site: usize, tag: &str) -> &'static str {
    resolve(plan, site, tag).map_or("", |p| p.auto_css)
}

pub(crate) fn html_attrs(plan: &Plan, site: usize, tag: &str) -> String {
    resolve(plan, site, tag).map_or_else(String::new, |p| {
        format!(" width=\"{}\" height=\"{}\"", p.dims.0, p.dims.1)
    })
}

pub(crate) fn js_attrs(plan: &Plan, site: usize, tag: &str) -> String {
    resolve(plan, site, tag).map_or_else(String::new, |p| {
        format!("width:'{}',height:'{}',", p.dims.0, p.dims.1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    fn minimal_jpeg(marker: u8, w: u16, h: u16) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        // APP1 EXIF segment (length 8 including length bytes)
        out.extend_from_slice(&[0xff, 0xe1, 0x00, 0x08, b'E', b'x', b'i', b'f', 0, 0]);
        // SOF0 / SOF2 segment
        out.extend_from_slice(&[0xff, marker, 0x00, 0x0b, 8]);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x11, 0, 0xff, 0xd9]);
        out
    }

    fn minimal_gif(magic: &[u8; 6], w: u16, h: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(magic);
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out
    }

    fn minimal_webp_vp8(w: u16, h: u16) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8 ");
        out[23..26].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        out[26..28].copy_from_slice(&w.to_le_bytes());
        out[28..30].copy_from_slice(&h.to_le_bytes());
        out
    }

    fn minimal_webp_vp8l(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; 25];
        out[0..4].copy_from_slice(b"RIFF");
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8L");
        out[20] = 0x2f;
        let bits = (w - 1) | ((h - 1) << 14);
        out[21..25].copy_from_slice(&bits.to_le_bytes());
        out
    }

    fn minimal_webp_vp8x(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8X");
        let wm = w - 1;
        let hm = h - 1;
        out[24] = (wm & 0xff) as u8;
        out[25] = ((wm >> 8) & 0xff) as u8;
        out[26] = ((wm >> 16) & 0xff) as u8;
        out[27] = (hm & 0xff) as u8;
        out[28] = ((hm >> 8) & 0xff) as u8;
        out[29] = ((hm >> 16) & 0xff) as u8;
        out
    }

    #[test]
    fn seeded_tx_img_dims_decoders() {
        assert_eq!(decode(&minimal_png(1200, 800)), Some((1200, 800)));
        assert_eq!(decode(&minimal_jpeg(0xc0, 640, 480)), Some((640, 480)));
        assert_eq!(decode(&minimal_jpeg(0xc2, 1600, 900)), Some((1600, 900)));
        assert_eq!(decode(&minimal_gif(b"GIF87a", 320, 200)), Some((320, 200)));
        assert_eq!(decode(&minimal_gif(b"GIF89a", 128, 64)), Some((128, 64)));
        assert_eq!(decode(&minimal_webp_vp8(800, 600)), Some((800, 600)));
        assert_eq!(decode(&minimal_webp_vp8l(512, 384)), Some((512, 384)));
        assert_eq!(decode(&minimal_webp_vp8x(1920, 1080)), Some((1920, 1080)));
        assert_eq!(
            decode(b"<?xml version=\"1.0\"?><!-- note --><svg width=\"640\" height=\"480\" viewBox=\"0 0 100 100\"></svg>"),
            Some((640, 480))
        );
        assert_eq!(
            decode(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320px\" height=\"240px\"/>"),
            Some((320, 240))
        );
        // Seeded refusals: viewBox-only SVG, percentage/em SVG, zero dims, truncated bytes.
        assert_eq!(decode(b"<svg viewBox=\"0 0 800 600\"></svg>"), None);
        assert_eq!(
            decode(b"<svg width=\"100%\" height=\"100%\" viewBox=\"0 0 800 600\"></svg>"),
            None
        );
        assert_eq!(decode(b"<svg width=\"10em\" height=\"5em\"></svg>"), None);
        assert_eq!(decode(b"<svg width=\"10.5\" height=\"20\"></svg>"), None);
        assert_eq!(decode(&minimal_png(0, 800)), None);
        assert_eq!(decode(&minimal_jpeg(0xc0, 640, 0)), None);
        assert_eq!(decode(&minimal_gif(b"GIF89a", 0, 10)), None);
        assert_eq!(decode(b"\x89PNG\r\n\x1a\nshort"), None);
        assert_eq!(decode(b"\xff\xd8\xff\xc0\x00\x04"), None);
    }

    #[test]
    fn seeded_tx_img_geometry_preservation_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        let assets_dir = dir.path().join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();
        std::fs::write(assets_dir.join("photo.png"), minimal_png(1200, 800)).unwrap();
        std::fs::write(
            assets_dir.join("diagram.svg"),
            b"<svg viewBox=\"0 0 800 450\"></svg>",
        )
        .unwrap();
        let src = concat!(
            "component App\n",
            "  state wide: bool = false\n",
            "  action toggle\n",
            "    wide = !wide\n",
            "  view\n",
            "    column\n",
            "      button press=toggle\n",
            "        text \"Toggle\"\n",
            "      image \"/assets/photo.png\" alt=\"Square\" testId=\"img-sq\" width=\"100%\" aspect-ratio=\"1 / 1\"\n",
            "      image \"/assets/photo.png\" alt=\"FixedW\" testId=\"img-w\" width=96 object-fit=\"contain\"\n",
            "      image \"/assets/photo.png\" alt=\"FixedH\" testId=\"img-h\" height=48\n",
            "      image \"/assets/photo.png\" alt=\"Both\" testId=\"img-both\" width=200 height=100\n",
            "      image \"/assets/photo.png\" alt=\"Bare\" testId=\"img-bare\"\n",
            "      image \"/assets/photo.png\" alt=\"Dyn\" testId=\"img-dyn\" width=(wide ? \"100%\" : \"200px\")\n",
            "      image \"/assets/diagram.svg\" alt=\"Svg\" testId=\"img-svg\" width=\"100%\" aspect-ratio=\"16 / 9\"\n",
        );
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"name":"Imgs","app":{"id":"test.imgs","name":"Imgs"}}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("app.contract"), src).unwrap();
        let out = dir.path().join("out");
        let built = crate::build(&crate::Build {
            app: dir.path().into(),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        // Five static sized/unsized raster images receive width="1200" height="800"; dynamic & viewBox-SVG omit it.
        assert_eq!(
            html.matches("width=\"1200\" height=\"800\"").count(),
            5,
            "expected exactly 5 static raster <img> elements to carry intrinsic width/height"
        );
        // Single-axis width/height CSS images receive author `height:auto` / `width:auto` rules.
        assert!(
            html.contains("height:auto"),
            "single-axis width images must emit height:auto"
        );
        assert!(
            html.contains("width:auto"),
            "single-axis height images must emit width:auto"
        );
        // VDOM JS also emits width:'1200',height:'800' for static raster <img> nodes.
        assert!(
            html.contains("width:'1200',height:'800',"),
            "VDOM JS must match SSR intrinsic width/height attributes"
        );
        // Incremental cache soundness: stamp-hit entry with `dims: None` reads once and populates `dims`.
        let compiled = contract::compile(src).unwrap();
        let plan = Plan::new(&compiled);
        let app_canon = dir.path().canonicalize().unwrap();
        let first = crate::assets::collect(&plan, &app_canon, None, false).unwrap();
        assert_eq!(first.reads, 2);
        assert_eq!(first.dims().get("assets/photo.png"), Some(&(1200, 800)));
        assert_eq!(first.dims().get("assets/diagram.svg"), None);
        let second =
            crate::assets::collect(&plan, &app_canon, Some(&first.fingerprints), false).unwrap();
        assert_eq!(
            second.reads, 0,
            "populated dims cache must hit with zero reads"
        );
        let mut stale = first.fingerprints.clone();
        stale.get_mut("assets/photo.png").unwrap().dims = None;
        let third = crate::assets::collect(&plan, &app_canon, Some(&stale), false).unwrap();
        assert_eq!(
            third.reads, 1,
            "stale cache entry missing dims must re-read once"
        );
        assert_eq!(third.dims().get("assets/photo.png"), Some(&(1200, 800)));
    }

    #[test]
    fn seeded_tx_authoring_shorthands_compile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"name":"Short","app":{"id":"test.short","name":"Short"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("views.contract"),
            concat!(
                "fn label() -> string = \"Ready\"\n",
                "component Badge\n",
                "  view\n",
                "    text label()\n",
            ),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app.contract"),
            concat!(
                "use Badge, label from \"./views.contract\"\n\n",
                "style Card\n",
                "  padding=\"10px 18px\"\n",
                "  margin=\"0 auto\"\n",
                "  border=\"1px solid #e2e8f0\"\n",
                "  border-bottom=\"1px solid #e2e8f0\"\n",
                "  border-radius=10\n",
                "  gap=12\n\n",
                "component App\n",
                "  state open: bool = false\n",
                "  state email: string = \"\"\n",
                "  action toggle\n",
                "    open = !open\n",
                "  action setEmail(v: string)\n",
                "    email = v\n",
                "  action send\n",
                "    open = true\n",
                "  view\n",
                "    column class=Card\n",
                "      Badge()\n",
                "      text label()\n",
                "      input type=\"email\" value=email input=setEmail submit=send aria-label=\"Email\"\n",
                "      button press=toggle\n",
                "        text \"Toggle\"\n",
                "      if open\n",
                "        for item in [\"One\", \"Two\"] key=item\n",
                "          text item\n",
            ),
        )
        .unwrap();
        let out = dir.path().join("out");
        let built = crate::build(&crate::Build {
            app: dir.path().into(),
            out,
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    }
}
