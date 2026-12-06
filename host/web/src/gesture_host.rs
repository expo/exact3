//! `Host<D>` wiring for main-thread Gesture Programs (`LLP 1215.001` D4).
//!
//! Kept in its own submodule so `host/web/src/host.rs` stays well under the 1,500-line
//! cap and `Still` hosts remain zero-cost (`P9`).

use crate::batch::Batch;
use crate::Host;
use exact_kernel::ViewId;
use exact_motion::gesture::{
    GestureError, GestureProgram, GestureProgramEvent, PointerSample, ProgramId, TouchAction,
};
use exact_runner::DataSource;

impl<D: DataSource> Host<D> {
    /// Registers a validated [`GestureProgram`] bound to `view` (`LLP 1215.001` D4).
    ///
    /// Resolves `view` to `motion_node(node.key)` internally and adopts multi-owner
    /// `Property::Height` slots when bound. Returns `Err` when motion is unlinked (`Still`).
    pub fn register_gesture_program(
        &mut self,
        view: ViewId,
        program: GestureProgram,
    ) -> Result<ProgramId, GestureError> {
        let Some(springs) = self.springs.linked_springs_mut() else {
            return Err(GestureError::InvalidSpec(
                "motion is not linked on this host",
            ));
        };
        springs.register_gesture_program(self.runner.kernel(), view, program)
    }

    /// Parses and registers a Contract `gesture="..."` DSL string on `view` (`LLP 1215.002`).
    pub fn register_gesture_dsl(
        &mut self,
        view: ViewId,
        dsl: &str,
    ) -> Result<Vec<ProgramId>, GestureError> {
        let Some(springs) = self.springs.linked_springs_mut() else {
            return Err(GestureError::InvalidSpec(
                "motion is not linked on this host",
            ));
        };
        springs.register_gesture_dsl(self.runner.kernel(), view, dsl)
    }

    /// Unregisters a [`GestureProgram`] by `id`, returning events and any serialized DOM batch.
    pub fn remove_gesture_program(&mut self, id: ProgramId) -> (Vec<GestureProgramEvent>, String) {
        let Some(springs) = self.springs.linked_springs_mut() else {
            return (Vec::new(), self.finish(Batch::new(), None));
        };
        let (events, lowered) = springs.remove_gesture_program(self.runner.kernel(), id);
        let mut batch = Batch::new();
        Self::emit_lowered(&mut batch, lowered);
        (events, self.finish(batch, None))
    }

    /// Computes the intersected 6-bit CSS [`TouchAction`] for `view`.
    pub fn gesture_touch_action(&self, view: ViewId) -> TouchAction {
        let Some(gestures) = self.springs.linked_gestures() else {
            return TouchAction::AUTO;
        };
        let Some(node) = self.runner.kernel().node(view) else {
            return TouchAction::AUTO;
        };
        gestures.touch_action_for_node(exact_kernel::motion::motion_node(node.key))
    }

    /// Steps one pointer sample through the session's [`exact_motion::gesture::GestureRuntime`],
    /// returning emitted program events and any serialized DOM spring/cancel batch.
    pub fn step_gesture_program(
        &mut self,
        sample: PointerSample,
        hit_views: &[ViewId],
    ) -> Result<(Vec<GestureProgramEvent>, String), GestureError> {
        let Some(springs) = self.springs.linked_springs_mut() else {
            return Err(GestureError::InvalidSpec(
                "motion is not linked on this host",
            ));
        };
        let (events, lowered) =
            springs.step_gesture_program(self.runner.kernel(), sample, hit_views)?;
        self.now_ms = self.now_ms.max(sample.time_s * 1000.0);
        let mut batch = Batch::new();
        Self::emit_lowered(&mut batch, lowered);
        Ok((events, self.finish(batch, None)))
    }

    /// Advances active recognizer deadlines up to `now_ms`, returning events and any DOM batch.
    pub fn advance_gesture_programs(
        &mut self,
        now_ms: f64,
    ) -> Result<(Vec<GestureProgramEvent>, String), GestureError> {
        let Some(springs) = self.springs.linked_springs_mut() else {
            return Err(GestureError::InvalidSpec(
                "motion is not linked on this host",
            ));
        };
        let (events, lowered) =
            springs.advance_gesture_programs(self.runner.kernel(), now_ms / 1000.0)?;
        self.now_ms = self.now_ms.max(now_ms);
        let mut batch = Batch::new();
        Self::emit_lowered(&mut batch, lowered);
        Ok((events, self.finish(batch, None)))
    }

    /// Returns the earliest active gesture deadline in milliseconds, or `None` when idle.
    pub fn gesture_next_deadline_ms(&self) -> Option<f64> {
        self.springs
            .linked_gestures()
            .and_then(|g| g.next_deadline())
            .map(|s| s * 1000.0)
    }
}
