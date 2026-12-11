//! Multi-run inline paragraph run collection (`LLP 1186.005` D1, `LLP 1186.003`).
//!
//! When a `Text` / `AbsentText` paragraph mounts child `Text` runs (`text`, `strong`,
//! `em`, `time` authored in Contract), collects those runs in tree order with their
//! authoritative `ComputedStyle` (including paint-only `color` and `text-decoration`)
//! and forwards them to `LayoutDriver::set_text_runs`.
use super::*;
use alloc::string::String;

#[inline]
fn is_text_slot(kind: LayoutKind) -> bool {
    matches!(kind, LayoutKind::Text | LayoutKind::AbsentText)
}

fn run_size_points(style: &ComputedStyle) -> f32 {
    let raw = if style.text.precise_size != 0 {
        f32::from_bits(style.text.precise_size)
    } else {
        style.font_size as f32 / 64.0
    };
    if raw.is_finite() && raw > 0.0 {
        raw
    } else {
        16.0
    }
}

fn run_decorations(style: &ComputedStyle) -> u8 {
    #[cfg(exact_typography)]
    {
        style.effective_decoration()
    }
    #[cfg(not(exact_typography))]
    {
        style.text_decoration_line()
    }
}

impl LayoutSeam {
    fn paragraph_root(&self, mut slot: SlotId) -> Option<SlotId> {
        let row = self.rows.get(slot)?;
        if !is_text_slot(row.kind) {
            return None;
        }
        let mut root = slot;
        while let Some(parent) = self.rows.get(slot).and_then(|r| r.parent) {
            let Some(prow) = self.rows.get(parent) else {
                break;
            };
            if !is_text_slot(prow.kind) {
                break;
            }
            root = parent;
            slot = parent;
        }
        Some(root)
    }

    fn collect_descendant_runs(
        &self,
        slot: SlotId,
        para_color: u32,
        out: &mut Vec<OwnedTextRun>,
    ) -> Result<(), CoreFault> {
        let mut cur = self.rows.get(slot).and_then(|r| r.first);
        while let Some(child) = cur {
            let Some(row) = self.rows.get(child) else {
                break;
            };
            let next = row.next;
            if is_text_slot(row.kind) {
                if row.first.is_some() {
                    self.collect_descendant_runs(child, para_color, out)?;
                } else if row.kind == LayoutKind::Text {
                    let style = row.style.get();
                    let size = run_size_points(&style);
                    let weight = match (style.text.weight, style.text.start.weight) {
                        (0, 0) => 400,
                        (0, start) => start,
                        (own, _) => own,
                    };
                    let color_rgba = if style.color != para_color {
                        style.color
                    } else {
                        0
                    };
                    let mut text = String::new();
                    row.text.with_str(|s| {
                        let tr = style.text_transform();
                        if tr != 0 {
                            text.push_str(&crate::style_ir::apply_text_transform(s, tr));
                        } else {
                            text.push_str(s);
                        }
                    });
                    out.try_reserve(1)?;
                    out.push(OwnedTextRun {
                        text,
                        size,
                        weight,
                        face: style.text.face,
                        leading: style.text.start.line_height(size),
                        letter_spacing: f32::from_bits(style.typography().spacing),
                        color_rgba,
                        decorations: run_decorations(&style),
                    });
                }
            }
            cur = next;
        }
        Ok(())
    }

    /// Rebuilds the outermost enclosing text paragraph's `OwnedTextRun` list when
    /// `slot` participates in a nested multi-run paragraph. O(1) no-op on ordinary
    /// single-run text nodes and non-text containers.
    pub(super) fn sync_paragraph_runs(
        &mut self,
        slot: SlotId,
        was_child_of: Option<SlotId>,
        driver: &mut Option<Box<dyn LayoutDriver>>,
    ) -> Result<(), CoreFault> {
        let Some(para) = was_child_of
            .and_then(|p| self.paragraph_root(p))
            .or_else(|| self.paragraph_root(slot))
        else {
            return Ok(());
        };
        let Some(prow) = self.rows.get(para) else {
            return Ok(());
        };
        // Fast path: plain single-run text with no children and not recovering from child unmount.
        if prow.first.is_none() && was_child_of.is_none() {
            return Ok(());
        }
        let para_color = prow.style.get().color;
        let mut runs = Vec::new();
        if prow.first.is_some() {
            self.collect_descendant_runs(para, para_color, &mut runs)?;
        }
        let payload = (!runs.is_empty()).then(|| runs.into_boxed_slice());
        if let Some(d) = driver.as_mut() {
            d.set_text_runs(para, payload)?;
        }
        self.needs_flush = true;
        Ok(())
    }
}
