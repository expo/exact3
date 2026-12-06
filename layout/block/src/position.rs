use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl MeasuredBlockFrame {
    pub(super) fn position_step(&mut self, ctx: &StepContext<'_>) -> FrameStep {
        if self.extras().position.is_none() {
            let Some(e) = self.extras().pending_oof.pop_front() else {
                self.phase = Phase::Publish;
                return FrameStep::Continue;
            };
            let style = ctx.tree.style(ctx.node);
            let child = ctx.tree.style(e.node);
            let contains = e.containing_block.is_some()
                || self.space.layout_root
                || ctx.tree.parent(ctx.node).is_none()
                || (style.position != Position::Static && child.position != Position::Fixed);
            // Column contents are a cut of the flow: the columns solver,
            // which knows the container's size, positions what they hold.
            if !contains || self.column_content() {
                self.extras().exported.push(e);
                return FrameStep::Continue;
            }
            let b = style.padding_edge_inset();
            let cb = PositioningContainer {
                padding_box: LayoutRect {
                    x: b.left,
                    y: b.top,
                    width: self.metrics.used(0, self.width) - b.left - b.right,
                    height: self.height - b.top - b.bottom,
                },
                writing: style.writing,
            };
            #[cfg(debug_assertions)]
            let e = self.seeded_static_entry(e, e.containing_block.unwrap_or(cb));
            match PositionedBox::new(e, solver(child), cb, self.space.env, ctx.tree) {
                #[cfg(debug_assertions)]
                Ok(position) if !self.applies(BlockRule::StaticPositionInContainingBlock) => {
                    self.extras().position = Some(Box::new(position.resolving_in_the_exporter()))
                }
                Ok(position) => self.extras().position = Some(Box::new(position)),
                Err(error) => return error.into(),
            }
        }
        match self.extras().position.as_mut().unwrap().step(ctx) {
            PositionedStep::Ask(question) => FrameStep::Ask(question),
            PositionedStep::Place(id, offset) => {
                self.extras().position = None;
                self.place(ctx, id, offset);
                FrameStep::Continue
            }
        }
    }
}
