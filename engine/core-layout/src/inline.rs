//! Opt-in Tier-2 inline text layout and glyph-line wire encoding for `CoreLayoutDriver`
//! (`LLP 1186.003` D4). Default Tier-1 drivers leave `CoreLayoutDriver::inline` as `None`
//! so Tier-1 plans link zero inline shaping or wire-encoding overhead (`P9`).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::ops::Range;

/// Session-local shared shaper forwarding `exact_layout::Shaper` to one `Rc<RefCell<_>>`.
struct SharedShaper(Rc<RefCell<dyn Shaper>>);

impl Shaper for SharedShaper {
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        self.0.borrow_mut().shape(req)
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.0.borrow_mut().metrics(font)
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.0.borrow_mut().fallback(text, style, lang)
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.0.borrow_mut().word_boundaries(text, lang)
    }
    fn capabilities(&self) -> ShaperCapabilities {
        self.0.borrow().capabilities()
    }
}

/// Per-session settled inline line IDs tracked transactionally for Tier-2 text boxes.
#[derive(Default)]
pub(crate) struct InlineState {
    pub(crate) lines: BTreeMap<SlotId, LinesId>,
    pub(crate) lines_before: Option<BTreeMap<SlotId, LinesId>>,
}

/// Block-only driver with the solvers' inline phase (links `exact-text` and
/// `exact-text-tables`). No plan selects it: it is the reading of what that phase weighs.
pub fn driver_block_with_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Full Tier-2 solver set (block + inline + flex + grid + `ButtonFrame` + measured leaves
/// for controls/images) wired to a session-local host `Shaper` (`LLP 1186.003` D4, `P12`).
pub fn driver_all_with_inline(shaper: Rc<RefCell<dyn Shaper>>) -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::flex_factory;
    table::register_grid_and_table(&mut reg);
    let flex_factory = reg.flex;
    let grid_factory = reg.grid;
    let buttons_for_cfg = buttons.clone();
    let shaper_for_cfg = shaper.clone();
    reg = reg.with_configured_factory(move |q| {
        if let Some(&(fits, inner)) = buttons_for_cfg.borrow().get(&q.node) {
            let node = q.node;
            let shaper_btn = shaper_for_cfg.clone();
            return Some(Ok(Box::new(exact_layout_block::ButtonFrame::new(
                &q.kind,
                fits,
                move |k| match inner {
                    Solver::Flex => flex_factory(node, k),
                    Solver::Grid => grid_factory(node, k),
                    _ => Ok(Box::new(
                        exact_layout_block::BlockFrame::new(k)
                            .with_block_alignment()
                            .with_font_services(Box::new(SharedShaper(shaper_btn.clone()))),
                    )),
                },
            ))));
        }
        if q.solver == Solver::Block {
            return Some(Ok(Box::new(
                exact_layout_block::BlockFrame::new(&q.kind)
                    .with_block_alignment()
                    .with_font_services(Box::new(SharedShaper(shaper_for_cfg.clone()))),
            )));
        }
        None
    });
    reg.register_measured_leaves();
    let mut driver = CoreLayoutDriver::new(reg, Some(buttons));
    driver.job.set_shaper(Some(Box::new(SharedShaper(shaper))));
    driver.inline = Some(Box::new(InlineState::default()));
    Box::new(driver)
}

/// Convert a core `ComputedStyle` into a Tier-2 `exact_layout::TextStyle`.
pub(crate) fn text_style(kind: LayoutKind, style: &ComputedStyle) -> TextStyle {
    let size = font_size(kind, style).points();
    let weight = if style.text.weight != 0 {
        style.text.weight
    } else {
        400
    };
    let text_align = match style.text.alignment {
        1 => TextAlign::Left,
        2 => TextAlign::Center,
        3 => TextAlign::Right,
        4 => TextAlign::Justify,
        6 => TextAlign::End,
        _ => TextAlign::Start,
    };
    let typo = style.typography();
    let white_space = match typo.whitespace {
        2 => WhiteSpace::Nowrap,
        4 => WhiteSpace::Pre,
        1 => WhiteSpace::PreWrap,
        3 => WhiteSpace::PreLine,
        _ => WhiteSpace::Normal,
    };
    let overflow_wrap = match typo.overflow_wrap {
        1 => OverflowWrap::BreakWord,
        2 => OverflowWrap::Anywhere,
        _ => OverflowWrap::Normal,
    };
    let spacing_px = f32::from_bits(typo.spacing);
    let letter_spacing = if spacing_px.is_finite() && spacing_px != 0.0 {
        LayoutUnit::saturating_from_f64(f64::from(spacing_px), Rounding::NearestAway)
            .unwrap_or(LayoutUnit::ZERO)
    } else {
        LayoutUnit::ZERO
    };
    let line_height = style
        .text
        .start
        .line_height(size)
        .filter(|h| h.is_finite() && *h > 0.0)
        .and_then(|h| LayoutUnit::saturating_from_f64(f64::from(h), Rounding::NearestAway).ok());
    TextStyle {
        font: FontStyle {
            font: FontId(0).at_size(size),
            size,
            weight,
            features: FeatureSetId(0),
        },
        white_space,
        overflow_wrap,
        text_align,
        letter_spacing,
        line_height,
        ..TextStyle::default()
    }
}

/// Encode settled `LineRecord`s into a UTF-8 Base64 `EXGL` v1 glyph-line payload.
///
/// Binary layout (little-endian):
/// - Header (12 B): magic `"EXGL"`, `version: u16 = 1`, `flags: u16 = 0`, `line_count: u32`
/// - Per line (24 B + runs): `origin_x: f32`, `origin_y: f32`, `baseline: f32`,
///   `used: f32`, `height: f32`, `run_count: u32`
/// - Per contiguous same-face run (12 B + glyphs): `face_index: u32`, `size_bits: u32`,
///   `glyph_count: u32`
/// - Per glyph (10 B): `gid: u16`, `x: f32`, `y: f32` (UIKit Y-down draw origin in points,
///   with `x_offset` added and `y_offset` subtracted so positive CoreText Y-up moves up).
pub(crate) fn encode_glyph_lines(records: &[LineRecord], font_size_px: f32) -> String {
    let size_bits = font_size_px.to_bits();
    let total_glyphs: usize = records.iter().map(|r| r.glyphs.len()).sum();
    let mut bytes = Vec::with_capacity(12 + records.len() * 36 + total_glyphs * 10);
    bytes.extend_from_slice(b"EXGL");
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for line in records {
        let origin_x = line.origin.x.raw() as f32 / 64.0;
        let origin_y = line.origin.y.raw() as f32 / 64.0;
        let baseline = line.baseline.raw() as f32 / 64.0;
        let used = line.used.raw() as f32 / 64.0;
        let height = line.height.raw() as f32 / 64.0;
        bytes.extend_from_slice(&origin_x.to_le_bytes());
        bytes.extend_from_slice(&origin_y.to_le_bytes());
        bytes.extend_from_slice(&baseline.to_le_bytes());
        bytes.extend_from_slice(&used.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        let run_count_at = bytes.len();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        let mut run_count = 0u32;
        let mut i = 0;
        while i < line.glyphs.len() {
            let face = line.glyphs[i].face;
            let mut end = i + 1;
            while end < line.glyphs.len() && line.glyphs[end].face == face {
                end += 1;
            }
            bytes.extend_from_slice(&face.to_le_bytes());
            bytes.extend_from_slice(&size_bits.to_le_bytes());
            bytes.extend_from_slice(&((end - i) as u32).to_le_bytes());
            for g in &line.glyphs[i..end] {
                let gid = u16::try_from(g.glyph.id).unwrap_or(0);
                let x = g.position.x.raw() as f32 / 64.0 + g.glyph.x_offset;
                let y = g.position.y.raw() as f32 / 64.0 - g.glyph.y_offset;
                bytes.extend_from_slice(&gid.to_le_bytes());
                bytes.extend_from_slice(&x.to_le_bytes());
                bytes.extend_from_slice(&y.to_le_bytes());
            }
            run_count += 1;
            i = end;
        }
        bytes[run_count_at..run_count_at + 4].copy_from_slice(&run_count.to_le_bytes());
    }
    base64_encode(&bytes)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((n >> 18) & 63) as usize]);
        out.push(TABLE[((n >> 12) & 63) as usize]);
        out.push(TABLE[((n >> 6) & 63) as usize]);
        out.push(TABLE[(n & 63) as usize]);
    }
    match chunks.remainder() {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize]);
            out.push(TABLE[((n >> 12) & 63) as usize]);
            out.push(b'=');
            out.push(b'=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize]);
            out.push(TABLE[((n >> 12) & 63) as usize]);
            out.push(TABLE[((n >> 6) & 63) as usize]);
            out.push(b'=');
        }
        _ => {}
    }
    String::from_utf8(out).expect("ASCII base64 is valid UTF-8")
}

impl CoreLayoutDriver {
    pub(crate) fn is_tier2_text(&self, kind: LayoutKind) -> bool {
        self.inline.is_some() && matches!(kind, LayoutKind::Text | LayoutKind::AbsentText)
    }

    pub(crate) fn uses_measured_leaf(&self, kind: LayoutKind) -> bool {
        !self.is_tier2_text(kind) && Self::is_measured_leaf(kind)
    }

    pub(crate) fn sync_inline_text(
        &mut self,
        key: NodeKey,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &DriverText,
    ) {
        if !self.is_tier2_text(kind) {
            return;
        }
        if kind == LayoutKind::Text {
            self.job.txn_set_text_style(key, text_style(kind, style));
            self.job.txn_set_text(key, String::from(&**text));
        } else {
            self.job.txn_set_text(key, String::new());
        }
    }

    pub(crate) fn sync_slot_inline_text(&mut self, id: SlotId) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&slot_key(id)) else {
            return Ok(());
        };
        if meta.is_caption || !self.is_tier2_text(meta.kind) {
            return Ok(());
        }
        let key = meta.key.ok_or(CoreFault::StaleSlot)?;
        let (kind, style, text) = (meta.kind, meta.style.clone(), meta.text.clone());
        self.sync_inline_text(key, kind, &style, &text);
        Ok(())
    }

    pub(crate) fn sync_inline_style(
        &mut self,
        key: NodeKey,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) {
        if self.inline.is_some() && kind == LayoutKind::Text {
            self.job.txn_set_text_style(key, text_style(kind, style));
        }
    }

    pub(crate) fn record_inline_lines(&mut self, slot: SlotId, lines: Option<LinesId>) {
        let Some(inline) = self.inline.as_mut() else {
            return;
        };
        let changed = inline.lines.get(&slot).copied() != lines;
        if !changed {
            return;
        }
        if self.txn_active && inline.lines_before.is_none() {
            inline.lines_before = Some(inline.lines.clone());
        }
        match lines {
            Some(id) => {
                inline.lines.insert(slot, id);
            }
            None => {
                inline.lines.remove(&slot);
            }
        }
    }

    pub(crate) fn clear_inline_lines(&mut self, slot: SlotId) {
        self.record_inline_lines(slot, None);
    }

    pub(crate) fn commit_inline(&mut self) {
        if let Some(inline) = self.inline.as_mut() {
            inline.lines_before = None;
        }
    }

    pub(crate) fn rollback_inline(&mut self) {
        if let Some(inline) = self.inline.as_mut() {
            if let Some(before) = inline.lines_before.take() {
                inline.lines = before;
            }
        }
    }

    pub(crate) fn encode_slot_glyph_lines(&self, id: SlotId) -> Option<String> {
        let inline = self.inline.as_ref()?;
        let lines_id = *inline.lines.get(&id)?;
        let meta = self.nodes.find(&slot_key(id))?;
        if meta.kind != LayoutKind::Text {
            return None;
        }
        let size = font_size(meta.kind, &meta.style).points();
        Some(
            self.job
                .with_lines(lines_id, |records| encode_glyph_lines(records, size)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_b64(input: &str) -> Vec<u8> {
        let val = |b: u8| -> u8 {
            match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => 0,
            }
        };
        let bytes = input.as_bytes();
        let mut out = Vec::new();
        for c in bytes.chunks_exact(4) {
            let n = (u32::from(val(c[0])) << 18)
                | (u32::from(val(c[1])) << 12)
                | (u32::from(val(c[2])) << 6)
                | u32::from(val(c[3]));
            out.push((n >> 16) as u8);
            if c[2] != b'=' {
                out.push((n >> 8) as u8);
            }
            if c[3] != b'=' {
                out.push(n as u8);
            }
        }
        out
    }

    #[test]
    fn tier2_inline_driver_emits_reflows_and_rolls_back_glyph_lines() {
        let shaper: Rc<RefCell<dyn Shaper>> = Rc::new(RefCell::new(DeterministicShaper::default()));
        let mut driver = driver_all_with_inline(shaper);
        let root = SlotId {
            slot: 1,
            generation: 1,
        };
        let text = SlotId {
            slot: 2,
            generation: 1,
        };
        let mut style = ComputedStyle::default();
        style.font_size = 16 * 64;
        let narrow = Constraints {
            width: 120 * 64,
            height: 600 * 64,
        };
        let wide = Constraints {
            width: 480 * 64,
            height: 600 * 64,
        };

        driver.begin();
        assert!(driver
            .mount(root, None, LayoutKind::Container, &style, "", Some(narrow))
            .unwrap());
        assert!(driver
            .mount(
                text,
                Some(root),
                LayoutKind::Text,
                &style,
                "Hello world from exact Tier 2 inline layout",
                None
            )
            .unwrap());
        let mut deltas = Vec::new();
        driver
            .flush_sync(&TextSource::default(), &mut |d| {
                deltas.push(d);
                Ok(())
            })
            .unwrap();
        while !driver.commit() {}

        let wire_narrow = driver
            .glyph_lines(text)
            .expect("Tier-2 text emits glyph lines");
        let raw_narrow = decode_b64(&wire_narrow);
        assert_eq!(&raw_narrow[0..4], b"EXGL");
        let lines_narrow = u32::from_le_bytes(raw_narrow[8..12].try_into().unwrap());
        assert!(
            lines_narrow >= 2,
            "narrow width must wrap into multiple lines, got {lines_narrow}"
        );

        // Resize wider in a turn, verify fewer lines, then roll back and verify restoration.
        driver.begin();
        driver.constrain_root(root, wide).unwrap();
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        let wire_wide = driver
            .glyph_lines(text)
            .expect("wider reflow keeps glyph lines");
        let raw_wide = decode_b64(&wire_wide);
        let lines_wide = u32::from_le_bytes(raw_wide[8..12].try_into().unwrap());
        assert!(
            lines_wide < lines_narrow,
            "wider width must reduce line count ({lines_wide} < {lines_narrow})"
        );
        while driver.rollback().is_none() {}
        assert_eq!(
            driver.glyph_lines(text).as_deref(),
            Some(wire_narrow.as_str())
        );

        // Tier-1 driver stays silent (`None`) for glyph_lines.
        let mut tier1 = driver_all_without_inline();
        tier1.begin();
        assert!(tier1
            .mount(root, None, LayoutKind::Container, &style, "", Some(narrow))
            .unwrap());
        assert!(tier1
            .mount(text, Some(root), LayoutKind::Text, &style, "Hello", None)
            .unwrap());
        tier1
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        while !tier1.commit() {}
        assert!(tier1.glyph_lines(text).is_none());
    }
}
