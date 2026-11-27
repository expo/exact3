use super::*;
use exact_text::lines::Line;
use std::collections::HashMap;
fn range(bytes: &mut Vec<u8>, r: &std::ops::Range<usize>) {
    for n in [r.start, r.end] {
        bytes.extend((n as u64).to_le_bytes())
    }
}
pub(super) struct LineOutput {
    line: Line,
    offset: LayoutPoint,
    glyph: usize,
    atomic: usize,
}
impl LineOutput {
    pub fn new(f: &mut BlockFrame, line: Line, offset: LayoutPoint) -> Self {
        f.adjoins = false;
        f.has_content = true;
        f.pending = MarginStrut::default();
        f.cursor = LayoutSum::ZERO
            .add_unit(offset.y)
            .add_unit(line.block)
            .add_unit(line.height);
        f.width = f.width.max(line.origin + line.used);
        f.baseline(
            Some(line.baseline),
            Some(line.baseline),
            offset.y + line.block,
        );
        let bytes = &mut f.lines;
        range(bytes, &line.bytes);
        range(bytes, &line.source);
        for n in [
            offset.x + line.origin,
            offset.y + line.block,
            line.height,
            line.baseline,
            line.used,
        ] {
            bytes.extend(n.raw().to_le_bytes())
        }
        bytes.push(line.forced.into());
        bytes.extend((line.glyphs.len() as u64).to_le_bytes());

        Self {
            line,
            offset,
            glyph: 0,
            atomic: 0,
        }
    }
    pub fn step(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        fragments: &HashMap<NodeKey, FragmentId>,
    ) -> Result<bool, UnitDiagnostic> {
        let bytes = &mut f.lines;
        let line = &self.line;
        let offset = self.offset;
        let end = (self.glyph + 128).min(line.glyphs.len());
        for g in &line.glyphs[self.glyph..end] {
            for n in [
                g.glyph.id,
                g.glyph.cluster,
                g.font.0,
                g.glyph.advance.to_bits(),
                g.glyph.x_offset.to_bits(),
                g.glyph.y_offset.to_bits(),
            ] {
                bytes.extend(n.to_le_bytes())
            }
            range(bytes, &g.source);
            for n in [offset.x + g.inline, offset.y + line.block + g.baseline] {
                bytes.extend(n.raw().to_le_bytes())
            }
        }

        self.glyph = end;
        if end < line.glyphs.len() {
            return Ok(false);
        }
        if self.atomic == 0 {
            bytes.extend((line.atomics.len() as u64).to_le_bytes());
        }
        if let Some(a) = line.atomics.get(self.atomic) {
            bytes.extend(a.node.index.to_le_bytes());
            bytes.extend(a.node.generation.to_le_bytes());
            range(bytes, &a.source);
            for n in [
                a.inline + offset.x,
                line.block + a.top + offset.y,
                a.size.width,
                a.size.height,
            ] {
                bytes.extend(n.raw().to_le_bytes())
            }

            let pos = translate(offset, point(a.inline, line.block + a.top));
            if let Some(&id) = fragments.get(&a.node) {
                let m = sides(
                    ctx.tree.style(a.node).margin,
                    f.metrics.inner(0),
                    ctx.tree.calc_table(),
                )?;
                f.place(ctx, id, translate(pos, point(m.left, m.top)));
            } else {
                f.pending_oof.push_back(OutOfFlow {
                    node: a.node,
                    static_position: pos,
                    static_writing: ctx.tree.style(ctx.node).writing,
                    containing_block: None,
                });
            }
            self.atomic += 1;
        }
        Ok(self.atomic == line.atomics.len())
    }
}
