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

/// Session-local slot populated once by [`attach_shaper`] before the first layout turn.
pub(crate) type LateShaperSlot = Rc<RefCell<Option<Rc<RefCell<dyn Shaper>>>>>;

/// Late-bound `Shaper` wrapper held by emit-selected `driver_*_tier2` factories.
struct LateShaper(LateShaperSlot);

impl LateShaper {
    fn with_shaper<R>(&self, f: impl FnOnce(&mut dyn Shaper) -> R) -> R {
        let shaper = self
            .0
            .borrow()
            .as_ref()
            .cloned()
            .expect("Tier-2 layout driver invoked before attach_shaper");
        let mut guard = shaper.borrow_mut();
        f(&mut *guard)
    }
}

impl Shaper for LateShaper {
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        self.with_shaper(|s| s.shape(req))
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.with_shaper(|s| s.metrics(font))
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.with_shaper(|s| s.fallback(text, style, lang))
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.with_shaper(|s| s.word_boundaries(text, lang))
    }
    fn capabilities(&self) -> ShaperCapabilities {
        let shaper = self
            .0
            .borrow()
            .as_ref()
            .cloned()
            .expect("Tier-2 layout driver invoked before attach_shaper");
        let guard = shaper.borrow();
        guard.capabilities()
    }
}

/// Function pointer installed only by `driver_all_with_inline` so Tier-1
/// builds (`hello`) link zero bytes of `exact-text` (`P9`).
type TightWidthFn =
    fn(&mut dyn Shaper, &str, &TextStyle, Direction, LayoutUnit, LayoutUnit) -> Option<i32>;

/// Per-session settled inline line IDs, host shaper, multi-run synthetic
/// inline children, and environment revision tracked transactionally for Tier-2 text.
pub(crate) struct InlineState {
    pub(crate) shaper: Rc<RefCell<dyn Shaper>>,
    pub(crate) tight_width: TightWidthFn,
    pub(crate) env_revision: u64,
    pub(crate) lines: BTreeMap<SlotId, LinesId>,
    pub(crate) lines_before: Option<BTreeMap<SlotId, LinesId>>,
    pub(crate) run_children: BTreeMap<SlotId, Vec<NodeKey>>,
    pub(crate) run_children_before: Option<BTreeMap<SlotId, Vec<NodeKey>>>,
}

impl InlineState {
    fn new(shaper: Rc<RefCell<dyn Shaper>>) -> Self {
        Self {
            shaper,
            tight_width: tight_width_with_exact_text,
            env_revision: 0,
            lines: BTreeMap::new(),
            lines_before: None,
            run_children: BTreeMap::new(),
            run_children_before: None,
        }
    }
}

fn tight_width_with_exact_text(
    shaper: &mut dyn Shaper,
    text: &str,
    style: &TextStyle,
    direction: Direction,
    max_w: LayoutUnit,
    prec: LayoutUnit,
) -> Option<i32> {
    let items = exact_text::items::Items::plain(text);
    let styles = [style.clone()];
    let settings = exact_text::lines::Settings {
        width: max_w,
        direction,
        ..Default::default()
    };
    let prepared = exact_text::lines::Prepared::new(&items, &styles, settings, shaper).ok()?;
    let tight = prepared
        .core
        .tight_width_exact(max_w, prec, Some(shaper))
        .ok()?;
    Some(tight.raw())
}

fn default_balance_policy() -> exact_text::lines::BalancePolicy {
    exact_text::lines::BalancePolicy {
        max_lines: 6,
        select: exact_text_balance::search,
    }
}

fn tier2_block_frame(kind: &QuestionKind, slot: &LateShaperSlot) -> Box<dyn SolverFrame> {
    Box::new(
        exact_layout_block::BlockFrame::new(kind)
            .with_block_alignment()
            .with_font_services(Box::new(LateShaper(slot.clone())))
            .with_inline_policies(None, Some(default_balance_policy())),
    )
}

#[inline(always)]
fn finish_tier2_plain(mut reg: SolverRegistry) -> Box<dyn LayoutDriver> {
    let slot: LateShaperSlot = Rc::new(RefCell::new(None));
    let slot_for_cfg = slot.clone();
    reg = reg.with_configured_factory(move |q| {
        (q.solver == Solver::Block).then(|| Ok(tier2_block_frame(&q.kind, &slot_for_cfg)))
    });
    reg.register_measured_leaves();
    let mut driver = CoreLayoutDriver::new(reg, None);
    driver.late_shaper = Some(slot);
    Box::new(driver)
}

#[inline(always)]
fn finish_tier2_buttons(mut reg: SolverRegistry) -> Box<dyn LayoutDriver> {
    let buttons: ButtonMap = Rc::new(RefCell::new(HashMap::new()));
    let slot: LateShaperSlot = Rc::new(RefCell::new(None));
    let flex_factory = reg.flex;
    let grid_factory = reg.grid;
    let buttons_for_cfg = buttons.clone();
    let slot_for_cfg = slot.clone();
    reg = reg.with_configured_factory(move |q| {
        if let Some(&(fits, inner)) = buttons_for_cfg.borrow().get(&q.node) {
            let node = q.node;
            let slot_btn = slot_for_cfg.clone();
            return Some(Ok(Box::new(exact_layout_block::ButtonFrame::new(
                &q.kind,
                fits,
                move |k| match inner {
                    Solver::Flex => flex_factory(node, k),
                    Solver::Grid => grid_factory(node, k),
                    _ => Ok(tier2_block_frame(k, &slot_btn)),
                },
            ))));
        }
        if q.solver == Solver::Block {
            return Some(Ok(tier2_block_frame(&q.kind, &slot_for_cfg)));
        }
        None
    });
    reg.register_measured_leaves();
    let mut driver = CoreLayoutDriver::new(reg, Some(buttons));
    driver.late_shaper = Some(slot);
    Box::new(driver)
}

/// Block-only driver with the solvers' inline phase (links `exact-text` and
/// `exact-text-tables`). No plan selects it: it is the reading of what that phase weighs.
pub fn driver_block_with_inline() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.register_measured_leaves();
    Box::new(CoreLayoutDriver::new(reg, None))
}

/// Block-only Tier-2 driver with late-bound shaper (`P9`: zero flex, grid, or `ButtonFrame`).
pub fn driver_block_tier2() -> Box<dyn LayoutDriver> {
    let reg = SolverRegistry::new(exact_layout_block::block_factory);
    finish_tier2_plain(reg)
}

/// Block + flex Tier-2 driver with late-bound shaper (`P9`: zero grid or `ButtonFrame`).
pub fn driver_flex_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::flex_factory;
    finish_tier2_plain(reg)
}

/// Block + row-only flex Tier-2 driver with late-bound shaper.
pub fn driver_rows_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::row_factory;
    finish_tier2_plain(reg)
}

/// Block + `ButtonFrame` Tier-2 driver with late-bound shaper.
pub fn driver_block_buttons_tier2() -> Box<dyn LayoutDriver> {
    let reg = SolverRegistry::new(exact_layout_block::block_factory);
    finish_tier2_buttons(reg)
}

/// Block + flex + `ButtonFrame` Tier-2 driver with late-bound shaper.
pub fn driver_flex_buttons_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::flex_factory;
    finish_tier2_buttons(reg)
}

/// Block + row-only flex + `ButtonFrame` Tier-2 driver with late-bound shaper.
pub fn driver_rows_buttons_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::row_factory;
    finish_tier2_buttons(reg)
}

/// Block + inline grid/table Tier-2 driver with late-bound shaper.
pub fn driver_grid_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_plain(reg)
}

/// Block + inline grid/table + flex Tier-2 driver with late-bound shaper.
pub fn driver_grid_flex_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::flex_factory;
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_plain(reg)
}

/// Block + inline grid/table + row-only flex Tier-2 driver with late-bound shaper.
pub fn driver_grid_rows_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::row_factory;
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_plain(reg)
}

/// Block + inline grid/table + `ButtonFrame` Tier-2 driver with late-bound shaper.
pub fn driver_grid_buttons_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_buttons(reg)
}

/// Block + inline grid/table + row-only flex + `ButtonFrame` Tier-2 driver with late-bound shaper.
pub fn driver_grid_rows_buttons_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::row_factory;
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_buttons(reg)
}

/// Full Tier-2 solver set (block + inline + flex + grid/table + `ButtonFrame`) with late-bound shaper.
pub fn driver_all_tier2() -> Box<dyn LayoutDriver> {
    let mut reg = SolverRegistry::new(exact_layout_block::block_factory);
    reg.flex = exact_layout_flex::flex_factory;
    table::register_inline_grid_and_table(&mut reg);
    finish_tier2_buttons(reg)
}

/// Attach a session-local host `Shaper` to a Tier-2 `CoreLayoutDriver` constructed by
/// `driver_*_tier2` (`LLP 1236.000` D1, `P9`, `P12`).
pub fn attach_shaper(
    driver: Box<dyn LayoutDriver>,
    shaper: Rc<RefCell<dyn Shaper>>,
) -> Result<Box<dyn LayoutDriver>, String> {
    let mut driver = (driver as Box<dyn core::any::Any>)
        .downcast::<CoreLayoutDriver>()
        .map_err(|_| String::from("attach_shaper requires CoreLayoutDriver"))?;
    let Some(slot) = driver.late_shaper.as_ref() else {
        return Err(String::from(
            "attach_shaper requires a Tier-2 driver constructor (driver_*_tier2)",
        ));
    };
    *slot.borrow_mut() = Some(shaper.clone());
    driver
        .job
        .set_shaper(Some(Box::new(SharedShaper(shaper.clone()))));
    driver.inline = Some(Box::new(InlineState::new(shaper)));
    Ok(driver)
}

/// Full Tier-2 solver set (block + inline + flex + grid + `ButtonFrame` + measured leaves
/// for controls/images) wired to a session-local host `Shaper` (`LLP 1186.003` D4, `P12`).
pub fn driver_all_with_inline(shaper: Rc<RefCell<dyn Shaper>>) -> Box<dyn LayoutDriver> {
    attach_shaper(driver_all_tier2(), shaper).expect("driver_all_tier2 accepts attach_shaper")
}

/// Map a core `TextFace` (`family`, `slant`) onto a portable `FontId`:
/// default sans upright stays `FontId(0)` so existing callers pay zero overhead,
/// while serif/monospace/rounded/italic map onto `FontId::generic(...)`.
fn face_font_id(face: exact_core::style_ir::TextFace, size: f32) -> FontId {
    let family = match face.family {
        3 | 4 => 1u8, // ui-serif / serif
        5 | 6 => 2u8, // ui-monospace / monospace
        7 => 3u8,     // ui-rounded
        _ => 0u8,     // system-ui / sans-serif
    };
    let italic = face.slant != 0;
    if family == 0 && !italic {
        FontId(0).at_size(size)
    } else {
        FontId::generic(family, italic).at_size(size)
    }
}

/// Convert a core `ComputedStyle` into a Tier-2 `exact_layout::TextStyle`.
pub(crate) fn text_style(kind: LayoutKind, style: &ComputedStyle) -> TextStyle {
    let size = font_size(kind, style).points();
    let weight = match (style.text.weight, style.text.start.weight) {
        (0, 0) => 400,
        (0, start) => start,
        (own, _) => own,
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
    let text_wrap = if typo.text_wrap_style == 1 {
        TextWrap::Balance
    } else if white_space == WhiteSpace::Nowrap {
        TextWrap::Nowrap
    } else {
        TextWrap::Wrap
    };
    TextStyle {
        font: FontStyle {
            font: face_font_id(style.text.face, size),
            size,
            weight,
            features: FeatureSetId(0),
        },
        white_space,
        text_wrap,
        overflow_wrap,
        text_align,
        letter_spacing,
        line_height,
        ..TextStyle::default()
    }
}

/// Build a `TextStyle` for one styled span inside a multi-run Tier-2 paragraph.
fn run_text_style(base: &TextStyle, run: &OwnedTextRun) -> TextStyle {
    let size = run.size;
    let weight = if run.weight != 0 {
        run.weight
    } else {
        base.font.weight
    };
    let font = if run.face.family != 0 || run.face.slant != 0 {
        face_font_id(run.face, size)
    } else {
        base.font.font.at_size(size)
    };
    let letter_spacing = if run.letter_spacing.is_finite() && run.letter_spacing != 0.0 {
        LayoutUnit::saturating_from_f64(f64::from(run.letter_spacing), Rounding::NearestAway)
            .unwrap_or(base.letter_spacing)
    } else {
        base.letter_spacing
    };
    let line_height = run
        .leading
        .filter(|h| h.is_finite() && *h > 0.0)
        .and_then(|h| LayoutUnit::saturating_from_f64(f64::from(h), Rounding::NearestAway).ok())
        .or(base.line_height);
    TextStyle {
        font: FontStyle {
            font,
            size,
            weight,
            features: base.font.features,
        },
        letter_spacing,
        line_height,
        ..base.clone()
    }
}

/// Per-span rich presentation override carried into `EXGL` v3 run headers.
#[derive(Clone, Debug)]
pub(crate) struct RunPresentation {
    pub range: Range<usize>,
    pub size: f32,
    pub color_rgba: u32,
    pub decorations: u8,
}

/// Encode settled `LineRecord`s into a UTF-8 Base64 `EXGL` v3 glyph-line payload
/// via the single-source `exact_scene::exgl` codec generated from `scene/tables/exgl.json`
/// (`P11`, `P15`, `LLP 1236.000` D2).
pub(crate) fn encode_glyph_lines(
    records: &[LineRecord],
    font_size_px: f32,
    default_decorations: u8,
    source_text: &str,
    rtl: bool,
    runs: &[RunPresentation],
) -> String {
    use exact_scene::exgl::{ExglDocument, ExglGlyph, ExglLine, ExglRun};
    let default_size_bits = font_size_px.to_bits();
    let style_for = |source_start: usize| -> (u32, u32, u8) {
        for r in runs {
            if source_start >= r.range.start && source_start < r.range.end {
                let deco = if r.decorations != 0 {
                    r.decorations
                } else {
                    default_decorations
                };
                return (r.size.to_bits(), r.color_rgba, deco);
            }
        }
        (default_size_bits, 0, default_decorations)
    };
    let mut lines = Vec::with_capacity(records.len());
    for line in records {
        let mut exgl_runs = Vec::new();
        let mut i = 0;
        while i < line.glyphs.len() {
            let face = line.glyphs[i].face;
            let (sz_bits, color_rgba, decorations) = style_for(line.glyphs[i].source.start);
            let mut end = i + 1;
            while end < line.glyphs.len()
                && line.glyphs[end].face == face
                && style_for(line.glyphs[end].source.start) == (sz_bits, color_rgba, decorations)
            {
                end += 1;
            }
            let mut glyphs = Vec::with_capacity(end - i);
            for g in &line.glyphs[i..end] {
                let gid = u16::try_from(g.glyph.id).unwrap_or(0);
                let src_start = u32::try_from(g.source.start).unwrap_or(0);
                let src_end = u32::try_from(g.source.end).unwrap_or(src_start);
                glyphs.push(ExglGlyph {
                    gid,
                    x: g.position.x.raw() as f32 / 64.0 + g.glyph.x_offset,
                    y: g.position.y.raw() as f32 / 64.0 - g.glyph.y_offset,
                    advance: g.glyph.advance,
                    source_start: src_start,
                    source_end: src_end,
                });
            }
            exgl_runs.push(ExglRun {
                face_index: face,
                size_bits: sz_bits,
                color_rgba,
                decorations,
                glyphs,
            });
            i = end;
        }
        lines.push(ExglLine {
            origin_x: line.origin.x.raw() as f32 / 64.0,
            origin_y: line.origin.y.raw() as f32 / 64.0,
            baseline: line.baseline.raw() as f32 / 64.0,
            used: line.used.raw() as f32 / 64.0,
            height: line.height.raw() as f32 / 64.0,
            runs: exgl_runs,
        });
    }
    let doc = ExglDocument {
        version: exact_scene::exgl::MAX_VERSION,
        rtl,
        source_text: String::from(source_text),
        lines,
    };
    exact_scene::exgl::encode_base64(&exact_scene::exgl::encode_v3(&doc))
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
        if self.text_runs.contains_key(&id) {
            self.sync_inline_text_runs(id, key, kind, &style, &text);
        } else {
            self.sync_inline_text(key, kind, &style, &text);
        }
        Ok(())
    }

    pub(crate) fn sync_inline_style(
        &mut self,
        key: NodeKey,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) {
        if self.is_tier2_text(kind) {
            self.job.txn_set_text_style(key, text_style(kind, style));
        }
    }

    /// Synchronizes synthetic `Display::Inline` child nodes for multi-run Tier-2
    /// styled spans (`set_text_runs`), reusing `layout/block`'s full CSS inline
    /// formatting context with transactional rollback (`P11`).
    pub(crate) fn sync_inline_text_runs(
        &mut self,
        id: SlotId,
        key: NodeKey,
        kind: LayoutKind,
        style: &ComputedStyle,
        fallback_text: &DriverText,
    ) {
        if !self.is_tier2_text(kind) {
            return;
        }
        let old_children = if let Some(inline) = self.inline.as_mut() {
            if self.txn_active && inline.run_children_before.is_none() {
                inline.run_children_before = Some(inline.run_children.clone());
            }
            inline.run_children.remove(&id).unwrap_or_default()
        } else {
            return;
        };
        for child in old_children {
            self.job.txn_remove_begin(child);
            while !self.job.txn_remove_step() {}
        }
        let base_ts = text_style(kind, style);
        self.job.txn_set_text_style(key, base_ts.clone());
        let runs = self.text_runs.get(&id).cloned();
        if let Some(runs) = runs.filter(|r| !r.is_empty()) {
            self.job.txn_set_text(key, String::new());
            let inline_box_style = BoxStyle {
                display: Display::Inline,
                ..BoxStyle::default()
            };
            let mut created = Vec::with_capacity(runs.len());
            for run in runs.iter() {
                let child = self.job.txn_insert(Some(key), inline_box_style.clone());
                self.job
                    .txn_set_text_style(child, run_text_style(&base_ts, run));
                self.job.txn_set_text(child, String::from(&*run.text));
                created.push(child);
            }
            if let Some(inline) = self.inline.as_mut() {
                inline.run_children.insert(id, created);
            }
            return;
        }
        if kind == LayoutKind::Text {
            self.job.txn_set_text(key, String::from(&**fallback_text));
        } else {
            self.job.txn_set_text(key, String::new());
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
        let old_children = if let Some(inline) = self.inline.as_mut() {
            if inline.run_children.contains_key(&slot) {
                if self.txn_active && inline.run_children_before.is_none() {
                    inline.run_children_before = Some(inline.run_children.clone());
                }
                inline.run_children.remove(&slot).unwrap_or_default()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        for child in old_children {
            self.job.txn_remove_begin(child);
            while !self.job.txn_remove_step() {}
        }
    }

    pub(crate) fn commit_inline(&mut self) {
        if let Some(inline) = self.inline.as_mut() {
            inline.lines_before = None;
            inline.run_children_before = None;
        }
    }

    pub(crate) fn rollback_inline(&mut self) {
        if let Some(inline) = self.inline.as_mut() {
            if let Some(before) = inline.lines_before.take() {
                inline.lines = before;
            }
            if let Some(before) = inline.run_children_before.take() {
                inline.run_children = before;
            }
        }
    }

    pub(crate) fn inline_env_revision(&self) -> EnvRevision {
        self.inline
            .as_ref()
            .map_or(EnvRevision(0), |s| EnvRevision(s.env_revision))
    }

    pub(crate) fn set_inline_env_revision(&mut self, rev: u64) {
        if let Some(inline) = self.inline.as_mut() {
            inline.env_revision = rev;
        }
    }

    /// Computes the exact minimal width (in 1/64 px) preserving the wrapped line
    /// count of a Tier-2 text slot at `max_width` (`LLP 1186.004` D4).
    pub(crate) fn compute_tight_text_width(
        &mut self,
        id: SlotId,
        max_width: i32,
        precision: i32,
    ) -> Option<i32> {
        let inline = self.inline.as_ref()?;
        let meta = self.nodes.find(&slot_key(id))?;
        if meta.kind != LayoutKind::Text || meta.text.is_empty() {
            return None;
        }
        let max_w = LayoutUnit::from_raw(max_width.max(0));
        let prec = LayoutUnit::from_raw(precision.max(1));
        let direction = if meta.style.direction == exact_core::style_ir::Direction::Rtl {
            Direction::Rtl
        } else {
            Direction::Ltr
        };
        let style = text_style(meta.kind, &meta.style);
        let mut shaper = inline.shaper.borrow_mut();
        (inline.tight_width)(&mut *shaper, &meta.text, &style, direction, max_w, prec)
    }

    pub(crate) fn encode_slot_glyph_lines(
        &self,
        id: SlotId,
        extra_decorations: u8,
    ) -> Option<String> {
        let inline = self.inline.as_ref()?;
        let lines_id = *inline.lines.get(&id)?;
        let meta = self.nodes.find(&slot_key(id))?;
        let has_runs = self.text_runs.get(&id).is_some_and(|r| !r.is_empty());
        if meta.kind != LayoutKind::Text && !(meta.kind == LayoutKind::AbsentText && has_runs) {
            return None;
        }
        let size = font_size(meta.kind, &meta.style).points();
        let default_decorations = meta.style.text_decoration_line() | extra_decorations;
        let rtl = meta.style.direction == exact_core::style_ir::Direction::Rtl;
        let mut owned_source = String::new();
        let mut run_styles: Vec<RunPresentation> = Vec::new();
        let source_text: &str =
            if let Some(runs) = self.text_runs.get(&id).filter(|r| !r.is_empty()) {
                for run in runs.iter() {
                    let start = owned_source.len();
                    owned_source.push_str(&run.text);
                    run_styles.push(RunPresentation {
                        range: start..owned_source.len(),
                        size: run.size,
                        color_rgba: run.color_rgba,
                        decorations: run.decorations,
                    });
                }
                &owned_source
            } else {
                &meta.text
            };
        Some(self.job.with_lines(lines_id, |records| {
            encode_glyph_lines(
                records,
                size,
                default_decorations,
                source_text,
                rtl,
                &run_styles,
            )
        }))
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
        let ver = u16::from_le_bytes(raw_narrow[4..6].try_into().unwrap());
        assert_eq!(ver, 3, "Tier-2 text emits EXGL v3");
        let lines_narrow = u32::from_le_bytes(raw_narrow[8..12].try_into().unwrap());
        let text_len = u32::from_le_bytes(raw_narrow[12..16].try_into().unwrap()) as usize;
        assert_eq!(
            &raw_narrow[16..16 + text_len],
            b"Hello world from exact Tier 2 inline layout"
        );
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
        assert!(tier1.tight_text_width(text, 200 * 64, 64).is_none());
    }

    /// Parses line `used` widths (in points) and run headers from a Base64 EXGL v3 payload.
    fn exgl_v2_line_widths(b64: &str) -> (String, Vec<f32>, Vec<(u32, f32, u32, u8, u32)>) {
        let raw = decode_b64(b64);
        assert_eq!(&raw[0..4], b"EXGL");
        let ver = u16::from_le_bytes(raw[4..6].try_into().unwrap());
        assert_eq!(ver, 3);
        let line_count = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
        let text_len = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
        let text = String::from_utf8(raw[16..16 + text_len].to_vec()).unwrap();
        let mut at = 16 + text_len;
        let mut widths = Vec::with_capacity(line_count);
        let mut runs_meta = Vec::new();
        for _ in 0..line_count {
            let used = f32::from_le_bytes(raw[at + 12..at + 16].try_into().unwrap());
            let run_count = u32::from_le_bytes(raw[at + 20..at + 24].try_into().unwrap()) as usize;
            at += 24;
            widths.push(used);
            for _ in 0..run_count {
                let face = u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
                let size = f32::from_le_bytes(raw[at + 4..at + 8].try_into().unwrap());
                let color = u32::from_le_bytes(raw[at + 8..at + 12].try_into().unwrap());
                let deco = raw[at + 12];
                let gcount = u32::from_le_bytes(raw[at + 13..at + 17].try_into().unwrap());
                at += 17 + (gcount as usize) * 22;
                runs_meta.push((face, size, color, deco, gcount));
            }
        }
        assert_eq!(at, raw.len());
        (text, widths, runs_meta)
    }

    #[test]
    fn tier2_text_wrap_balance_and_tight_width() {
        use exact_core::{
            style_ir::{StyleIr, StyleOperand, StylePropId, StyleRule, StyleSite, StyleValue},
            CoreSession,
        };
        let shaper: Rc<RefCell<dyn Shaper>> = Rc::new(RefCell::new(DeterministicShaper::default()));
        let mut session = CoreSession::new(1);
        session.set_layout_driver(Some(driver_all_with_inline(shaper)));
        let phrase = "Balanced headlines avoid an awkward short orphan word";

        let font_rule = StyleRule {
            selector: Default::default(),
            specificity: 0,
            order: 0,
            property: StylePropId::FONT_SIZE,
            operand: StyleOperand::Value(StyleValue::Length(16 * 64)),
        };
        let greedy_site = StyleSite::new(StyleIr::compile(&[font_rule.clone()]).unwrap());
        let bal_site = StyleSite::new(
            StyleIr::compile(&[
                font_rule,
                StyleRule {
                    selector: Default::default(),
                    specificity: 0,
                    order: 1,
                    property: StylePropId::TEXT_WRAP_STYLE,
                    operand: StyleOperand::Value(StyleValue::Keyword(1)),
                },
            ])
            .unwrap(),
        );

        let box_w = 240 * 64;
        let space = Constraints::new(box_w, 600 * 64);
        let (root, greedy_slot, balanced_slot) = session
            .turn(|turn| {
                let root =
                    turn.layout_node("", None, LayoutKind::Container, space, greedy_site.clone())?;
                let g = turn.layout_node(
                    phrase,
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    greedy_site.clone(),
                )?;
                let b = turn.layout_node(
                    phrase,
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    bal_site.clone(),
                )?;
                Ok((root, g, b))
            })
            .unwrap();
        assert_eq!(
            session
                .computed_style(balanced_slot)
                .unwrap()
                .typography()
                .text_wrap_style,
            1
        );

        let (_, greedy_w, _) = exgl_v2_line_widths(&session.glyph_lines(greedy_slot).unwrap());
        let (_, bal_w, _) = exgl_v2_line_widths(&session.glyph_lines(balanced_slot).unwrap());
        assert_eq!(greedy_w.len(), bal_w.len(), "balance preserves line count");
        assert!(greedy_w.len() >= 2);
        let spread = |ws: &[f32]| {
            let max = ws.iter().copied().fold(0.0f32, f32::max);
            let min = ws.iter().copied().fold(f32::MAX, f32::min);
            max - min
        };
        assert!(
            spread(&bal_w) < spread(&greedy_w),
            "balanced line spread ({bal_w:?}) must be strictly tighter than greedy ({greedy_w:?})"
        );

        // Exact shrink-wrap width (`tight_width_exact`) finds a width <= max_width
        // that preserves line count without overflow.
        let tight = session
            .tight_text_width(greedy_slot, box_w, 64)
            .expect("Tier-2 tight_text_width returns Some");
        assert!(tight > 0 && tight <= box_w);
        session
            .turn(|turn| {
                turn.constrain_root(root, Constraints::new(tight, 600 * 64))?;
                Ok(())
            })
            .unwrap();
        let (_, tight_w, _) = exgl_v2_line_widths(&session.glyph_lines(greedy_slot).unwrap());
        assert_eq!(
            tight_w.len(),
            greedy_w.len(),
            "tight width must preserve line count"
        );
    }

    #[test]
    fn tier2_multi_run_inline_spans_and_env_revision_invalidation() {
        struct CountingShaper {
            inner: DeterministicShaper,
            shapes: usize,
        }
        impl Shaper for CountingShaper {
            fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
                self.shapes += 1;
                self.inner.shape(req)
            }
            fn metrics(&mut self, font: FontId) -> FontMetrics {
                self.inner.metrics(font)
            }
            fn fallback(
                &mut self,
                text: &str,
                style: &FontStyle,
                lang: Lang,
            ) -> Vec<(Range<usize>, FontId)> {
                self.inner.fallback(text, style, lang)
            }
            fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
                self.inner.word_boundaries(text, lang)
            }
            fn capabilities(&self) -> ShaperCapabilities {
                self.inner.capabilities()
            }
        }
        let shaper_rc = Rc::new(RefCell::new(CountingShaper {
            inner: DeterministicShaper::default(),
            shapes: 0,
        }));
        let mut driver = driver_all_with_inline(shaper_rc.clone());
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

        driver.begin();
        assert!(driver
            .mount(
                root,
                None,
                LayoutKind::Container,
                &style,
                "",
                Some(Constraints {
                    width: 320 * 64,
                    height: 600 * 64
                })
            )
            .unwrap());
        assert!(driver
            .mount(
                text,
                Some(root),
                LayoutKind::Text,
                &style,
                "Plain hello world",
                None
            )
            .unwrap());
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        while !driver.commit() {}
        let shapes_after_first = shaper_rc.borrow().shapes;
        assert!(shapes_after_first > 0);

        // Resizing width reuses cached `PreparedCore` with zero new shaping calls.
        driver.begin();
        driver
            .constrain_root(
                root,
                Constraints {
                    width: 200 * 64,
                    height: 600 * 64,
                },
            )
            .unwrap();
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        while !driver.commit() {}
        assert_eq!(
            shaper_rc.borrow().shapes,
            shapes_after_first,
            "same env_revision resize must hit PreparedCore cache"
        );

        // Bumping env_revision invalidates cached PreparedCore and triggers re-shaping.
        driver.begin();
        driver.set_env_revision(1);
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        while !driver.commit() {}
        assert!(
            shaper_rc.borrow().shapes > shapes_after_first,
            "bumping env_revision must invalidate PreparedCore cache and re-shape"
        );

        // Multi-run styled spans emit distinct sizes, colors, and decorations in EXGL v3 and roll back cleanly.
        let before_wire = driver.glyph_lines(text).unwrap();
        driver.begin();
        driver
            .set_text_runs(
                text,
                Some(Box::from([
                    OwnedTextRun {
                        text: String::from("Bold "),
                        size: 22.0,
                        weight: 700,
                        face: exact_core::style_ir::TextFace {
                            family: 3, // ui-serif
                            slant: 1,  // italic
                            numeric: 0,
                        },
                        leading: None,
                        letter_spacing: 0.0,
                        color_rgba: 0x007A_FFFF,
                        decorations: 1, // underline
                    },
                    OwnedTextRun {
                        text: String::from("regular"),
                        size: 14.0,
                        weight: 400,
                        face: exact_core::style_ir::TextFace {
                            family: 5, // ui-monospace
                            slant: 0,
                            numeric: 0,
                        },
                        leading: None,
                        letter_spacing: 0.0,
                        color_rgba: 0xFF3B_30FF,
                        decorations: 2, // line-through
                    },
                ])),
            )
            .unwrap();
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        let (src, _, runs) = exgl_v2_line_widths(&driver.glyph_lines(text).unwrap());
        assert_eq!(src, "Bold regular");
        assert!(
            runs.iter()
                .any(|r| (r.1 - 22.0).abs() < 1e-3 && r.2 == 0x007A_FFFF && r.3 == 1)
                && runs
                    .iter()
                    .any(|r| (r.1 - 14.0).abs() < 1e-3 && r.2 == 0xFF3B_30FF && r.3 == 2),
            "EXGL v3 must preserve distinct multi-run sizes, colors, and decorations, got {runs:?}"
        );
        while driver.rollback().is_none() {}
        assert_eq!(
            driver.glyph_lines(text).as_deref(),
            Some(before_wire.as_str())
        );
    }

    #[test]
    fn flex_item_intrinsic_size_keywords_shrink_wrap_to_content() {
        use exact_core::style_ir::{
            literal::{value, Literal},
            Display as CoreDisplay, FlexDirection as CoreFlexDir, StylePropId, StyleValue,
        };
        assert_eq!(
            value(StylePropId::WIDTH, Literal::Str("min-content")),
            Some(StyleValue::Keyword(0))
        );
        assert_eq!(
            value(StylePropId::WIDTH, Literal::Str("max-content")),
            Some(StyleValue::Keyword(1))
        );
        assert_eq!(
            value(StylePropId::WIDTH, Literal::Str("fit-content")),
            Some(StyleValue::Keyword(2))
        );

        let shaper_rc = Rc::new(RefCell::new(DeterministicShaper::default()));
        let mut driver = driver_all_with_inline(shaper_rc);
        let mut flex_col = ComputedStyle::default();
        flex_col.display = CoreDisplay::Flex;
        flex_col.flex_direction = CoreFlexDir::Column;
        let make_child = |kw: StyleValue| {
            let mut st = ComputedStyle::default();
            st.width = kw;
            st
        };
        let min_style = make_child(StyleValue::Keyword(0));
        let max_style = make_child(StyleValue::Keyword(1));
        let fit_style = make_child(StyleValue::Keyword(2));

        driver.begin();
        let root = SlotId::initial(1);
        let min_box = SlotId::initial(2);
        let max_box = SlotId::initial(3);
        let fit_box = SlotId::initial(4);
        assert!(driver
            .mount(
                root,
                None,
                LayoutKind::Container,
                &flex_col,
                "",
                Some(Constraints {
                    width: 300 * 64,
                    height: 600 * 64,
                }),
            )
            .unwrap());
        for (slot, st) in [
            (min_box, &min_style),
            (max_box, &max_style),
            (fit_box, &fit_style),
        ] {
            assert!(driver
                .mount(
                    slot,
                    Some(root),
                    LayoutKind::Text,
                    st,
                    "Alpha beta gamma",
                    None
                )
                .unwrap());
        }
        let mut frames = BTreeMap::new();
        driver
            .flush_sync(&TextSource::default(), &mut |d| {
                frames.insert(d.id, d.rect.width);
                Ok(())
            })
            .unwrap();
        while !driver.commit() {}
        let w_min = frames[&min_box];
        let w_max = frames[&max_box];
        let w_fit = frames[&fit_box];
        assert!(
            w_min > 0 && w_min < w_max && w_fit == w_max && w_max < 300 * 64,
            "expected 0 < min-content ({w_min}) < max-content ({w_max}) == fit-content ({w_fit}) < 300pt"
        );
    }

    #[test]
    fn session_glyph_lines_preserves_paint_only_text_decoration() {
        use exact_core::layout_seam::Constraints;
        use exact_core::style_ir::{StyleIr, StyleOperand, StylePropId, StyleSite, StyleValue};
        use exact_core::CoreSession;

        let shaper: Rc<RefCell<dyn Shaper>> = Rc::new(RefCell::new(DeterministicShaper::default()));
        let mut session = CoreSession::new(1);
        session.set_layout_driver(Some(driver_all_with_inline(shaper)));
        let empty = StyleSite::new(StyleIr::compile(&[]).unwrap());
        let (under, strike) = session
            .turn(|turn| {
                let root = turn.layout_node(
                    "",
                    None,
                    LayoutKind::Container,
                    Constraints::new(240 * 64, 200 * 64),
                    empty.clone(),
                )?;
                let u = turn.layout_node(
                    "Underlined link",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    empty.clone(),
                )?;
                let s = turn.layout_node(
                    "Deprecated text",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    empty.clone(),
                )?;
                // Paint-only TEXT_DECORATION leaves `layout_equal == true` so
                // `driver.set_style` is skipped; `CoreSession::glyph_lines` must
                // still forward the settled decoration bitmask to EXGL v3.
                turn.set_style_value(
                    u,
                    StylePropId::TEXT_DECORATION,
                    Some(StyleOperand::Value(StyleValue::Keyword(1))),
                )?;
                turn.set_style_value(
                    s,
                    StylePropId::TEXT_DECORATION,
                    Some(StyleOperand::Value(StyleValue::Keyword(2))),
                )?;
                Ok((u, s))
            })
            .unwrap();
        let (_, _, under_runs) = exgl_v2_line_widths(&session.glyph_lines(under).unwrap());
        let (_, _, strike_runs) = exgl_v2_line_widths(&session.glyph_lines(strike).unwrap());
        assert_eq!(under_runs[0].3, 1, "underline bit must reach EXGL v3");
        assert_eq!(strike_runs[0].3, 2, "line-through bit must reach EXGL v3");
    }

    #[test]
    fn nested_text_children_form_multi_run_paragraph_and_roll_back() {
        use exact_core::layout_seam::Constraints;
        use exact_core::style_ir::{StyleIr, StyleOperand, StylePropId, StyleSite, StyleValue};
        use exact_core::{CoreFault, CoreSession};

        let shaper: Rc<RefCell<dyn Shaper>> = Rc::new(RefCell::new(DeterministicShaper::default()));
        let mut session = CoreSession::new(1);
        session.set_layout_driver(Some(driver_all_with_inline(shaper)));
        let empty = StyleSite::new(StyleIr::compile(&[]).unwrap());
        let (para, link) = session
            .turn(|turn| {
                let root = turn.layout_node(
                    "",
                    None,
                    LayoutKind::Container,
                    Constraints::new(260 * 64, 200 * 64),
                    empty.clone(),
                )?;
                let p = turn.layout_node(
                    "",
                    Some(root),
                    LayoutKind::AbsentText,
                    Constraints::default(),
                    empty.clone(),
                )?;
                let _lead = turn.layout_node(
                    "Read ",
                    Some(p),
                    LayoutKind::Text,
                    Constraints::default(),
                    empty.clone(),
                )?;
                let lnk = turn.layout_node(
                    "docs",
                    Some(p),
                    LayoutKind::Text,
                    Constraints::default(),
                    empty.clone(),
                )?;
                turn.set_style_value(
                    lnk,
                    StylePropId::COLOR,
                    Some(StyleOperand::Value(StyleValue::Color(0x007a_ffff))),
                )?;
                turn.set_style_value(
                    lnk,
                    StylePropId::TEXT_DECORATION,
                    Some(StyleOperand::Value(StyleValue::Keyword(1))),
                )?;
                Ok((p, lnk))
            })
            .unwrap();
        let before_wire = session.glyph_lines(para).unwrap();
        let (src, _, runs) = exgl_v2_line_widths(&before_wire);
        assert_eq!(src, "Read docs");
        assert!(
            runs.iter()
                .any(|&(_, _, color, deco, _)| color == 0x007a_ffff && deco == 1),
            "expected colored underlined child run in paragraph EXGL v3, got {runs:?}"
        );
        // Refused edit to a child run must roll back the paragraph's EXGL v3 wire cleanly.
        let _ = session.turn(|turn| -> Result<(), CoreFault> {
            turn.set_style_value(
                link,
                StylePropId::TEXT_DECORATION,
                Some(StyleOperand::Value(StyleValue::Keyword(2))),
            )?;
            Err(CoreFault::DivByZero)
        });
        assert_eq!(session.glyph_lines(para).unwrap(), before_wire);
    }

    #[test]
    fn late_shaper_attaches_to_block_only_and_grid_tier2_drivers_and_refuses_tier1() {
        let shaper: Rc<RefCell<dyn Shaper>> = Rc::new(RefCell::new(DeterministicShaper::default()));
        // Tier-1 driver must reject attach_shaper.
        assert!(attach_shaper(driver_block_without_inline(), shaper.clone()).is_err());

        // Block-only Tier-2 driver shapes text cleanly after attach_shaper and guards reservations.
        let mut driver = attach_shaper(driver_block_tier2(), shaper.clone()).unwrap();
        let root = SlotId::initial(1);
        let text = SlotId::initial(2);
        let mut style = ComputedStyle::default();
        style.font_size = 16 * 64;
        driver.begin();
        assert!(driver
            .mount(
                root,
                None,
                LayoutKind::Container,
                &style,
                "",
                Some(Constraints::new(240 * 64, 400 * 64))
            )
            .unwrap());
        assert!(driver
            .mount(
                text,
                Some(root),
                LayoutKind::Text,
                &style,
                "Balanced Tier-2 text with live time reservation",
                None
            )
            .unwrap());
        // Setting a `<time>` reservation on a Tier-2 text node must NOT attach a Tier-1 leaf
        // over the inline paragraph.
        driver
            .set_text_reservation(text, Some("999 days ago\n59 minutes ago"))
            .unwrap();
        driver
            .flush_sync(&TextSource::default(), &mut |_| Ok(()))
            .unwrap();
        while !driver.commit() {}
        let wire = driver
            .glyph_lines(text)
            .expect("reservation must not clobber Tier-2 inline glyph lines");
        let (src, widths, _) = exgl_v2_line_widths(&wire);
        assert_eq!(src, "Balanced Tier-2 text with live time reservation");
        assert!(!widths.is_empty());
    }
}
