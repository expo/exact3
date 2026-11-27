use super::*;
enum Stage {
    Start,
    Shrink,
    Place,
}
pub(super) struct Positioned {
    entry: OutOfFlow,
    space: ConstraintSpace,
    insets: [Option<U>; 4],
    m: LayoutSides,
    origin: LayoutPoint,
    bounds: [U; 2],
    /// The containing block's direction decides an over-constrained axis.
    rtl: bool,
    stage: Stage,
}
impl Positioned {
    fn offset(&self, axis: usize, extent: U, style: &BoxStyle) -> U {
        let (start, end, ms, me, origin) = if axis == 0 {
            (3, 1, self.m.left, self.m.right, self.origin.x)
        } else {
            (0, 2, self.m.top, self.m.bottom, self.origin.y)
        };
        match (self.insets[start], self.insets[end]) {
            (Some(lo), Some(hi)) => {
                let spare = self.bounds[axis] - lo - hi - extent - ms - me;
                let rtl = axis == 0 && self.rtl;
                let shift = match (style.margin[start], style.margin[end]) {
                    (LengthValue::Auto, LengthValue::Auto) if axis == 1 || spare >= Z => {
                        U::from_raw(spare.raw() / 2)
                    }
                    (LengthValue::Auto, LengthValue::Auto) if !rtl => Z,
                    (LengthValue::Auto, _) => spare,
                    (_, LengthValue::Auto) => Z,
                    _ if rtl => spare,
                    _ => Z,
                };
                origin + lo + ms + shift
            }
            (Some(lo), None) => origin + lo + ms,
            (None, Some(hi)) => origin + self.bounds[axis] - hi - extent - me,
            (None, None) => self.entry.static_offset(axis, extent, self.m),
        }
    }
    fn new(
        f: &BlockFrame,
        ctx: &StepContext<'_>,
        entry: OutOfFlow,
    ) -> Result<Self, UnitDiagnostic> {
        let b = ctx.tree.style(ctx.node).border;
        let (origin, bounds, writing) = match entry.containing_block {
            Some(cb) => {
                let r = cb.padding_box;
                (point(r.x, r.y), [r.width, r.height], cb.writing)
            }
            None => (
                point(b.left, b.top),
                [
                    f.metrics.used(0, f.width) - b.left - b.right,
                    f.height - b.top - b.bottom,
                ],
                ctx.tree.style(ctx.node).writing,
            ),
        };
        let s = ctx.tree.style(entry.node);
        let calc = ctx.tree.calc_table();
        let [inline, block] = bounds.map(Some);
        let insets = resolve_lengths(s.inset, [block, inline, block, inline], calc)?;
        let m = sides(s.margin, inline, calc)?;
        let mut space = f.child_space(ctx, entry.node);
        space.available = bounds.map(Available::Definite);
        space.percent_basis = bounds.map(Some);
        space.new_formatting_context = true;
        let metrics = Metrics::new(s, &space, calc)?;
        for (a, (before, after, margin)) in [(3, 1, m.left + m.right), (0, 2, m.top + m.bottom)]
            .into_iter()
            .enumerate()
        {
            if s.size[a] == LengthValue::Auto {
                if let (Some(l), Some(r)) = (insets[before], insets[after]) {
                    space.available[a] = Available::Definite((bounds[a] - l - r - margin).max(Z));
                    if a == 1 {
                        space.fixed[a] =
                            Some((metrics.clamp(a, bounds[a] - l - r - margin), Definite(true)))
                    }
                }
            }
        }
        Ok(Self {
            entry,
            space,
            insets,
            m,
            origin,
            bounds,
            rtl: writing.reversed_physical_axes()[0],
            stage: Stage::Start,
        })
    }
}
impl BlockFrame {
    pub(super) fn position_step(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        if self.position.is_none() {
            let Some(e) = self.pending_oof.pop_front() else {
                self.phase = Phase::Publish;
                return FrameStep::Continue;
            };
            let contains = e.containing_block.is_some()
                || ctx.tree.parent(ctx.node).is_none()
                || (ctx.tree.style(ctx.node).position != Position::Static
                    && ctx.tree.style(e.node).position != Position::Fixed);
            if !contains {
                self.exported.push(e);
                return FrameStep::Continue;
            }
            match Positioned::new(self, ctx, e) {
                Ok(position) => self.position = Some(position),
                Err(error) => return error.into(),
            }
        }
        let mut p = self.position.take().unwrap();
        let n = p.entry.node;
        let s = ctx.tree.style(n);
        let step = match p.stage {
            Stage::Start
                if s.size[0] == LengthValue::Auto
                    && (p.insets[3].is_none() || p.insets[1].is_none()) =>
            {
                p.stage = Stage::Shrink;
                Self::intrinsic_question(ctx, n, &p.space)
            }
            Stage::Start => {
                p.stage = Stage::Place;
                self.ask_box(ctx, n, p.space.clone())
            }
            Stage::Shrink => {
                let FrameAnswer::Intrinsic(v) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                let static_x = p.entry.static_position.x - p.origin.x;
                let offer = match p.insets {
                    [_, None, _, None] if p.entry.static_writing.reversed_physical_axes()[0] => {
                        static_x
                    }
                    [_, None, _, None] => p.bounds[0] - static_x,
                    [_, right, _, left] => p.bounds[0] - left.unwrap_or(Z) - right.unwrap_or(Z),
                } - p.m.left
                    - p.m.right;
                p.space.available[0] =
                    Available::Definite(v.max_content.min(offer).max(v.min_content));
                p.stage = Stage::Place;
                self.ask_box(ctx, n, p.space.clone())
            }
            Stage::Place => {
                let FrameAnswer::Layout(id) = ctx.child.unwrap().unwrap() else {
                    unreachable!()
                };
                let size = ctx.arena.get(id).size;
                let x = p.offset(0, size.width, s);
                let y = p.offset(1, size.height, s);
                self.hold(ctx, id);
                self.place(ctx, id, point(x, y));
                return FrameStep::Continue;
            }
        };
        self.position = Some(p);
        step
    }
}
