//! Resumable flex layout (LLP 1186 §§2–4, 6a).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;
mod alignment;
mod distribution;
mod fast_path;
mod geometry;
mod intrinsic;
mod item;
mod layout;
mod resume;

use exact_layout::*;
pub use fast_path::{diagnose_fast_path_exit, FastPathExitReason};

enum State {
    Initial(QuestionKind),
    Layout(Box<layout::Layout>),
    Intrinsic(Box<intrinsic::Intrinsic>),
}

pub struct FlexFrame {
    state: State,
    enable_fast: bool,
    resume: Option<Box<dyn resume::Resuming>>,
}

impl FlexFrame {
    fn new(kind: &QuestionKind, enable_fast: bool) -> Self {
        Self {
            state: State::Initial(kind.clone()),
            enable_fast,
            resume: None,
        }
    }
}

impl SolverFrame for FlexFrame {
    fn finished_children(&self, run: CompletedChildren<'_>) {
        if matches!(&self.state, State::Layout(f) if f.independent) {
            run.keep();
        }
    }
    fn resume(&mut self, saved: &SavedChildren<'_>) -> bool {
        let State::Initial(QuestionKind::Layout(space)) = &self.state else {
            return false;
        };
        let resumed = saved
            .placements()
            .and_then(|ctx| resume::Resume::new(ctx, space));
        self.resume = resumed.map(|resume| Box::new(resume) as _);
        self.resume.is_some()
    }
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if !budget.charge(1) {
            return FrameStep::Continue;
        }
        match &mut self.state {
            State::Initial(kind) => {
                let tree = ctx.tree;
                let nested_row = |node| {
                    let s = tree.style(node);
                    s.display == Display::Flex
                        && s.is_scroll_container()
                        && s.align_items == AlignItems::Baseline
                };
                if nested_row(ctx.node)
                    && tree.parent(ctx.node).is_some_and(nested_row)
                    && tree.children(ctx.node).iter().any(|&n| {
                        let s = tree.style(n);
                        s.display != Display::None
                            && s.column_style().breaks.contains(&ColumnBreak::Force)
                    })
                    && core::iter::successors(tree.parent(ctx.node), |&n| tree.parent(n))
                        .any(|n| tree.style(n).establishes_columns())
                {
                    return FrameStep::Refuse(LayoutRefusal::UnsupportedFragmentation(
                        "forced breaks inside nested baseline-aligned scrolling rows",
                    ));
                }
                let initialized = match kind {
                    QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
                        layout::Layout::new(ctx.node, space.clone(), ctx, self.enable_fast).map(
                            |mut frame| {
                                if let Some(resume) = self.resume.take() {
                                    frame.resume(resume);
                                }
                                State::Layout(Box::new(frame))
                            },
                        )
                    }
                    QuestionKind::Intrinsic(input) => {
                        intrinsic::Intrinsic::new(ctx.node, *input, ctx)
                            .map(|frame| State::Intrinsic(Box::new(frame)))
                    }
                };
                match initialized {
                    Ok(state) => self.state = state,
                    Err(error) => return error.into(),
                }
                FrameStep::Continue
            }
            State::Layout(frame) => {
                #[cfg(debug_assertions)]
                let before = frame.scroll_visits();
                let step = frame.step(
                    ctx,
                    #[cfg(debug_assertions)]
                    budget,
                );
                #[cfg(debug_assertions)]
                {
                    budget.layout_work.scroll_rectangles +=
                        frame.scroll_visits().saturating_sub(before);
                }
                step
            }
            State::Intrinsic(frame) => frame.step(
                ctx,
                #[cfg(debug_assertions)]
                budget,
            ),
        }
    }
}

pub fn flex_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(FlexFrame::new(kind, true)))
}

/// A frame that neither keeps a layout nor resumes one, and links nothing that does.
struct Whole(FlexFrame);
impl SolverFrame for Whole {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        self.0.step(ctx, budget)
    }
}

/// `flex_factory` for trees no flex container of which is a column, so that none is laid
/// out again from a layout it kept. In any tree it lays out what `flex_factory` does.
pub fn row_factory(_: NodeKey, kind: &QuestionKind) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(Whole(FlexFrame::new(kind, true))))
}

/// Reference path for development comparisons. Uses the same registry boundary.
pub fn general_flex_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(FlexFrame::new(kind, false)))
}

pub fn register_flex(registry: &mut SolverRegistry) {
    registry.flex = flex_factory;
}
