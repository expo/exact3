//! `Host<D>` wiring for main-thread Gesture Programs (`LLP 1215.001` D4).
//!
//! Kept in its own submodule so `host/web/src/host.rs` stays well under the 1,500-line
//! cap and `Still` hosts remain zero-cost (`P9`).

use crate::batch::Batch;
use crate::Host;
use exact_kernel::{NodeKey, ViewId};
use exact_motion::gesture::{
    GestureCommit, GestureCommitKind, GestureError, GestureProgram, GestureProgramEvent,
    PointerSample, ProgramId, TouchAction,
};
use exact_runner::{DataSource, Event, Timed};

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
        let batch_json = self.finish_gesture_batch(batch, &events);
        Ok((events, batch_json))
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
        let batch_json = self.finish_gesture_batch(batch, &events);
        Ok((events, batch_json))
    }

    /// Dispatches any `GestureProgramEvent::Commit` actions into `self.runner` (`LLP 1215.003`)
    /// and folds resulting tree/motion diffs into `batch`.
    fn finish_gesture_batch(&mut self, batch: Batch, events: &[GestureProgramEvent]) -> String {
        let mut receipts: Vec<Timed> = Vec::new();
        let mut first_error: Option<String> = None;
        for ev in events {
            let GestureProgramEvent::Commit(commit) = ev else {
                continue;
            };
            if let Some((view, runner_event)) = self.resolve_gesture_commit(commit) {
                let outcome = self.runner.dispatch_at(view, runner_event, self.now_ms);
                receipts.extend(outcome.receipts);
                if first_error.is_none() {
                    first_error = outcome.error.map(|e| format!("{e:?}"));
                }
            }
        }
        if receipts.is_empty() && first_error.is_none() {
            self.finish(batch, None)
        } else {
            self.batch_from(batch, &receipts, first_error.as_deref())
        }
    }

    fn resolve_gesture_commit(&self, commit: &GestureCommit) -> Option<(ViewId, Event)> {
        if !commit.is_valid() {
            return None;
        }
        let key = NodeKey {
            index: (commit.node & 0xffff_ffff) as u32,
            generation: (commit.node >> 32) as u32,
        };
        let view = self.runner.kernel().node_by_key(key)?.id;
        let event = match &commit.kind {
            GestureCommitKind::SwipeRight => Event::Swiperight,
            GestureCommitKind::SwipeLeft => Event::Swipeleft,
            GestureCommitKind::DoubleTap => Event::Dblclick,
            GestureCommitKind::LongPress => Event::LongPress,
            GestureCommitKind::PanRelease { vx, vy } => Event::PanRelease(*vx, *vy),
            GestureCommitKind::DetentRelease { target, velocity } => Event::DetentRelease {
                target: *target,
                velocity: *velocity,
            },
            GestureCommitKind::HeightRelease { height, velocity } => Event::HeightRelease {
                height: *height,
                velocity: *velocity,
            },
            GestureCommitKind::TransformRelease {
                x,
                y,
                scale,
                vx,
                vy,
                vscale,
            } => Event::TransformRelease {
                x: *x,
                y: *y,
                scale: *scale,
                vx: *vx,
                vy: *vy,
                vscale: *vscale,
            },
            GestureCommitKind::ReorderDrop(drop) => Event::ReorderDrop {
                item: drop.item_key.clone(),
                before: drop.before_key.clone(),
            },
        };
        Some((view, event))
    }

    /// Returns the earliest active gesture deadline in milliseconds, or `None` when idle.
    pub fn gesture_next_deadline_ms(&self) -> Option<f64> {
        self.springs
            .linked_gestures()
            .and_then(|g| g.next_deadline())
            .map(|s| s * 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_motion::gesture::PointerPhase;

    struct NoData;
    impl DataSource for NoData {
        fn query(
            &mut self,
            name: &str,
            _: &[exact_runner::Value],
        ) -> Result<exact_runner::Value, exact_runner::DataError> {
            Err(exact_runner::DataError::UnknownSource(name.into()))
        }
    }

    #[test]
    fn gesture_program_commits_dispatch_into_runner_on_web_wasm_host() {
        let src = r#"
component App
  state swipes = 0
  state detent = 0
  action onRight
    swipes = swipes + 1
  action onSnap(target, velocity)
    detent = target
  view
    column
      column gesture="swipe(both, knee=64, commit=110)" swiperight=onRight testId="card"
        text `Swipes: ${swipes}`
      column gesture="detents(translate, 0, 300, 600)" detentrelease=onSnap testId="sheet"
        text `Detent: ${detent}`
"#;
        crate::link::link_for_tests();
        crate::link::link(crate::link::Linked {
            dataset: Some(crate::document::dataset),
            ..crate::link::linked()
        });
        let plan = contract::compile(src).unwrap().encode();
        let (mut host, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let find = |h: &crate::Host<NoData>, tid: &str| {
            let k = h.runner().kernel();
            k.node_by_key(k.find_by_test_id(tid)[0]).unwrap().id
        };
        let card = find(&host, "card");
        let sheet = find(&host, "sheet");

        // 1. Swipe card right past knee -> commits SwipeRight action into runner!
        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Down, 40.0, 20.0, 0.0),
            &[card],
        )
        .unwrap();
        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Move, 56.0, 20.0, 0.01),
            &[],
        )
        .unwrap();
        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Move, 140.0, 20.0, 0.04),
            &[],
        )
        .unwrap();
        let (evs, batch) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Up, 140.0, 20.0, 0.05),
                &[],
            )
            .unwrap();
        assert!(evs
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Commit(_))));
        assert!(
            batch.contains("Swipes: 1"),
            "expected swipe commit in DOM batch: {batch}"
        );

        // 2. Drag detent sheet downward -> commits DetentRelease action into runner!
        host.step_gesture_program(
            PointerSample::new(2, PointerPhase::Down, 50.0, 0.0, 1.0),
            &[sheet],
        )
        .unwrap();
        host.step_gesture_program(
            PointerSample::new(2, PointerPhase::Move, 50.0, 16.0, 1.01),
            &[],
        )
        .unwrap();
        host.step_gesture_program(
            PointerSample::new(2, PointerPhase::Move, 50.0, 330.0, 1.04),
            &[],
        )
        .unwrap();
        let (evs2, batch2) = host
            .step_gesture_program(
                PointerSample::new(2, PointerPhase::Up, 50.0, 330.0, 1.05),
                &[],
            )
            .unwrap();
        assert!(evs2
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Commit(_))));
        assert!(
            batch2.contains("Detent: 600"),
            "expected detent commit in DOM batch: {batch2}"
        );
    }
}
