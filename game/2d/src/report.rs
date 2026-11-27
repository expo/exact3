use super::*;
use exact_game_render_core::{Placed, Seen};

/// What kind of 2D primitive a [`Seen`] record drew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DrawnKind {
    Sprite,
    Circle,
    Ring,
    Arc,
    Box,
    Line,
    Capsule,
    Glyph(char),
    TextGlyph,
}

/// Decoded look-report metadata for a record drawn by [`Sprites`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Reported2d {
    pub rect: [f32; 4],
    pub depth: f32,
    pub layer: i16,
    pub order: Order,
    pub blend: Blend,
    pub kind: DrawnKind,
    pub colour: [u8; 4],
}

/// Decodes a [`Seen`] entry produced by [`Sprites`] into its 2D kind, layer,
/// order, blend, screen bounds and colour. Returns `None` for other producers.
pub fn describe(seen: &Seen) -> Option<Reported2d> {
    if seen.producer != "sprites" {
        return None;
    }
    let meta = seen.record.words[1];
    let kind = match meta & 0xF {
        KIND_SPRITE | layers::KIND_NEAREST | layers::KIND_LINEAR => DrawnKind::Sprite,
        #[cfg(debug_assertions)]
        layers::KIND_PLACEHOLDER => DrawnKind::Sprite,
        KIND_DIGIT => DrawnKind::Glyph(font::glyph_char(((meta >> 8) & 0xFF) as u8)?),
        KIND_TEXT => DrawnKind::TextGlyph,
        KIND_CIRCLE | KIND_CIRCLE_AS_BOX => DrawnKind::Circle,
        KIND_RING => DrawnKind::Ring,
        KIND_ARC => DrawnKind::Arc,
        KIND_BOX => DrawnKind::Box,
        KIND_LINE => DrawnKind::Line,
        KIND_CAPSULE => DrawnKind::Capsule,
        _ => return None,
    };
    let blend = [Blend::Opaque, Blend::Alpha, Blend::Add][(((meta >> 4) & 0x3) as usize).min(2)];
    Some(Reported2d {
        rect: seen.placed.rect,
        depth: seen.placed.depth,
        layer: (meta >> 16) as u16 as i16,
        order: sort::decode_order(seen.record.sort),
        blend,
        kind,
        colour: seen.placed.tint,
    })
}

/// Aggregate report for one [`Text`] look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReportedText {
    pub rect: [f32; 4],
    pub lines: u8,
    pub characters: u8,
    pub replaced: u8,
}

/// Decodes the summary record emitted once for each [`Text`].
pub fn describe_text(seen: &Seen) -> Option<ReportedText> {
    if seen.producer != "sprites" || seen.record.words[1] & 0xF != KIND_TEXT_META {
        return None;
    }
    let [characters, lines, replaced, _] = seen.record.words[0].to_le_bytes();
    Some(ReportedText {
        rect: seen.placed.rect,
        lines,
        characters,
        replaced,
    })
}

/// Digest of representative text-layout bits, for the architecture check.
#[doc(hidden)]
pub fn text_layout_digest() -> u64 {
    let supplied = GlyphSet::new(
        GlyphSetId::new(7),
        [8, 7],
        vec![255; 8 * 7 * 4],
        8.0,
        7.0,
        '?',
        vec![
            Glyph::new('?', [0, 0, 3, 7], 4.0, Vec2::ZERO),
            Glyph::new('A', [3, 0, 3, 7], 4.0, Vec2::ZERO),
            Glyph::new('V', [6, 0, 2, 7], 3.0, Vec2::ZERO),
        ],
    )
    .kerning(vec![(('A', 'V'), -1.0)]);
    let prepared = text::prepare(&[font::ascii_set(), supplied]);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for (alignment, set) in [
        (Alignment::Start, GlyphSetId::BUILTIN),
        (Alignment::Center, GlyphSetId::new(7)),
        (Alignment::End, GlyphSetId::new(7)),
    ] {
        let value = Text::new("AV\nA?~", 7.25, [255; 4])
            .alignment(alignment)
            .line_gap(1.5)
            .set(set);
        let layout = text::layout(&value, &prepared.sets);
        let counts = [
            layout.lines as u32,
            layout.characters as u32,
            layout.replaced as u32,
        ];
        let records = layout.glyphs.iter().flat_map(|glyph| {
            [
                glyph.part,
                glyph.glyph.character as u32,
                glyph.at.x.to_bits(),
                glyph.at.y.to_bits(),
                glyph.glyph.cell[0],
                glyph.glyph.cell[1],
                glyph.glyph.cell[2],
                glyph.glyph.cell[3],
                u32::from(glyph.replacement),
            ]
        });
        for word in layout
            .rect
            .into_iter()
            .map(f32::to_bits)
            .chain(counts)
            .chain(records)
        {
            for byte in word.to_le_bytes() {
                hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

fn f32_at(p: &[u8; PAYLOAD], at: usize) -> f32 {
    f32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}

/// Where the look report reads a sprite's colour: the sample its payload holds, or,
/// for a sprite of a layer, the producer's pixels now at the place the payload holds,
/// so a write after its sync is reported.
pub(crate) trait Sample {
    fn sample(&self, word1: u32, held: [u8; 4]) -> [u8; 4];
}

/// The payload's sample, for sprites that asked for no layers.
impl Sample for () {
    #[inline(always)]
    fn sample(&self, _: u32, held: [u8; 4]) -> [u8; 4] {
        held
    }
}

/// A record's rectangle about its pose, its draw layer, its colour as tinted and its
/// parallax factor.
pub(crate) fn local_bounds<S: Sample>(
    posed: &exact_game_render_core::Posed<'_>,
    source: &S,
) -> Option<([f32; 4], i32, [u8; 4], f32)> {
    let p: &[u8; PAYLOAD] = posed.payload.try_into().ok()?;
    let word1 = posed.record.words[1];
    if word1 & FLAG_RIM != 0 {
        return None;
    }
    let (kind, layer) = (word1 & 0xF, (word1 >> 16) as u16 as i16 as i32);
    if kind >= 14 {
        return None;
    }
    let colour = posed.record.words[0].to_le_bytes();
    let sprite = matches!(
        kind,
        KIND_SPRITE | layers::KIND_NEAREST | layers::KIND_LINEAR
    );
    // A development build's placeholder has a sprite's geometry and no texels.
    #[cfg(debug_assertions)]
    let placed = kind == layers::KIND_PLACEHOLDER;
    #[cfg(not(debug_assertions))]
    let placed = false;
    let (x0, y0, x1, y1, tint) =
        if sprite || placed || kind == KIND_DIGIT || kind == KIND_TEXT || kind == KIND_TEXT_META {
            let mut tint = colour;
            if sprite {
                let sample = source.sample(word1, [p[40], p[41], p[42], p[43]]);
                for c in 0..4 {
                    tint[c] = ((sample[c] as u32 * colour[c] as u32 * 2 + 255) / 510) as u8;
                }
            }
            let (w, h, px, py) = (f32_at(p, 0), f32_at(p, 4), f32_at(p, 8), f32_at(p, 12));
            let (ox, oy) = (f32_at(p, 32), f32_at(p, 36));
            (
                -px * w + ox,
                -py * h + oy,
                (1.0 - px) * w + ox,
                (1.0 - py) * h + oy,
                tint,
            )
        } else {
            let (cx, cy) = (f32_at(p, 0), f32_at(p, 4));
            let (hx, hy) = (f32_at(p, 8) + f32_at(p, 32), f32_at(p, 12) + f32_at(p, 32));
            (cx - hx, cy - hy, cx + hx, cy + hy, colour)
        };
    Some(([x0, y0, x1, y1], layer, tint, f32_at(p, 44)))
}

pub(super) fn place<S: Sample>(view: &ViewMath, out: &mut Reported<'_>, source: &S) {
    out.each(|posed| {
        let ([x0, y0, x1, y1], layer, tint, _) = local_bounds(posed, source)?;
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for [lx, ly] in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
            let [x, y, _] = view.project(posed.pose.transform(Vec3::new(lx, ly, 0.0)))?;
            rect = [
                rect[0].min(x),
                rect[1].min(y),
                rect[2].max(x),
                rect[3].max(y),
            ];
        }
        let center = Vec3::new((x0 + x1) * 0.5, (y0 + y1) * 0.5, 0.0);
        let depth = view.project(posed.pose.transform(center))?[2];
        Some(Placed::new(rect, depth).layer(layer).tint(tint))
    });
}
