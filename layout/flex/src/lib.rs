//! Resumable flex layout (LLP 1186 §§2–4, 6a).
#![forbid(unsafe_code)]

mod alignment;
mod distribution;
mod fast_path;
mod geometry;
mod intrinsic;
mod item;
mod layout;

use exact_layout::*;
pub use fast_path::{diagnose_fast_path_exit, FastPathExitReason};

enum State {
    Initial(QuestionKind),
    Layout(Box<layout::Layout>),
    Intrinsic(Box<intrinsic::Intrinsic>),
}

type ReplacedItem = fn(&dyn LayoutTree, NodeKey) -> bool;

pub struct FlexFrame {
    is_replaced: ReplacedItem,
    state: State,
    enable_fast: bool,
}

impl FlexFrame {
    fn new(kind: &QuestionKind, enable_fast: bool) -> Self {
        Self {
            state: State::Initial(kind.clone()),
            enable_fast,
            is_replaced: |_, _| false,
        }
    }
    /// A plan with replaced elements supplies their identity from its node table.
    /// The layout tree itself exposes the preferred ratio but not the element kind.
    pub fn with_replaced_items(
        kind: &QuestionKind,
        is_replaced: fn(&dyn LayoutTree, NodeKey) -> bool,
    ) -> Self {
        Self {
            is_replaced,
            ..Self::new(kind, true)
        }
    }
}

impl SolverFrame for FlexFrame {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if !budget.charge(1) {
            return FrameStep::Continue;
        }
        match &mut self.state {
            State::Initial(kind) => {
                let initialized = match kind {
                    QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
                        layout::Layout::new(
                            ctx.node,
                            space.clone(),
                            ctx,
                            self.enable_fast,
                            self.is_replaced,
                        )
                        .map(|frame| State::Layout(Box::new(frame)))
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
            State::Layout(frame) => frame.step(
                ctx,
                self.is_replaced,
                #[cfg(debug_assertions)]
                budget,
            ),
            State::Intrinsic(frame) => frame.step(ctx, self.is_replaced),
        }
    }
}

pub fn flex_factory(
    _: NodeKey,
    kind: &QuestionKind,
) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
    Ok(Box::new(FlexFrame::new(kind, true)))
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
