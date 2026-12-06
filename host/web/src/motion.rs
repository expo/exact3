//! Springs on the web: the evaluator runs once per release, as a compiler.
//!
//! @ref LLP 1002 D2 (on the web a spring is lowered, not evaluated per frame)
//! @ref LLP 1003 §4 (the seam: `Kernel::motion_sync`)
//!
//! CSS plays every easing transition itself. A `-exact-spring()` it cannot, so the
//! host keeps the same [`Engine`] every native host runs, feeds it each
//! commit through the kernel's seam, seeks it to the commit's clock, and asks
//! it for the frames of any spring that just started — including one that
//! interrupts a transition in flight, whose release value and velocity the
//! engine takes from the curve it was on (CSS Transitions §3, the same rule
//! natively). Nothing here runs per frame: the engine is sampled once per
//! commit and the browser interpolates the frames.
//!
//! Motion is a linked capability (LLP 1047 D3): the host holds a
//! [`Motion`], which is [`Still`] unless the app's entry registered
//! [`springs`], so an app that uses no spring or hold carries no engine.

use exact_kernel::motion::{motion_node, targets, transitions, MotionSync};
use exact_kernel::{CommitReceipt, Kernel, NodeKey, ViewId};
use exact_motion::gesture::{
    GestureError, GestureEventKind, GestureProgram, GestureProgramEvent, GestureRuntime,
    PointerPhase, PointerSample, ProgramId, TouchAction,
};
use exact_motion::{
    Change, Engine, EngineError, HoldEnd, HoldStart, HoldToken, LayoutCause, Property,
    SpringDescriptor, TransformHold, Value,
};
use std::collections::BTreeMap;

/// What the page must do about one property's spring after a commit.
#[derive(Debug, Clone, PartialEq)]
pub enum Lowered {
    /// Play these frames, evenly spaced over `duration` seconds after
    /// `delay` seconds, replacing whatever was playing on the property.
    Start {
        /// The node.
        view: ViewId,
        /// The property.
        property: Property,
        /// The engine's clock when this was lowered, seconds: `delay`
        /// counts from here.
        at: f64,
        /// Seconds before the first frame.
        delay: f64,
        /// Seconds from the first frame to the last.
        duration: f64,
        /// The frames; the last is the target.
        values: Vec<Value>,
    },
    /// Stop playing: the property is no longer under a spring (the style is
    /// its value, or a CSS transition is).
    Cancel {
        /// The node.
        view: ViewId,
        /// The property.
        property: Property,
    },
    /// Eligibility or explicit ownership ended. Remove held DOM overrides as
    /// well as playback, even when removing the Engine slot emitted no frame.
    Retire {
        /// The node's last live view id.
        view: ViewId,
        /// Only this property is retired.
        property: Property,
    },
    /// A commit while drag timelines are bound, or one that unbound the
    /// last (LLP 1057.003 D4): the page's glue, which seeks consumers
    /// itself, follows them again.
    Timelines,
}

/// Springs and holds: the motion capability's seam (LLP 1047 D3). The host
/// calls it at every commit and for every hold; [`Still`] answers when the
/// artifact doesn't link motion, and [`springs`] is the engine an entry
/// registers when its plan uses it.
pub trait Motion {
    /// The engine's clock, seconds.
    fn now(&self) -> f64;
    /// When the last spring in flight ends, seconds; `None` when none is.
    fn settle_time(&self) -> Option<f64>;
    /// The spring engine, when the artifact links one.
    fn linked_engine(&self) -> Option<&Engine>;
    /// Keyframe compilations so far.
    #[cfg(test)]
    fn frame_compilations(&self) -> usize;
    /// Number of property springs retained for the current mounted tree.
    fn playing_count(&self) -> usize;
    /// The registered numeric-height owner.
    fn height_owner(&self) -> Option<(NodeKey, ViewId)>;
    /// Register the numeric-height owner, or clear it.
    fn set_height_owner(
        &mut self,
        kernel: &Kernel,
        view: Option<ViewId>,
    ) -> Result<Vec<Lowered>, &'static str>;
    /// A live hold's token.
    fn token(&self, serial: u64) -> Option<HoldToken>;
    /// A live hold's measured velocity at `now` (LLP 1057.001 §3).
    fn hold_velocity(&self, serial: u64, now: f64) -> Option<Value>;
    /// Record the value a constrained display actually shows for a hold.
    fn track_hold(&mut self, serial: u64, now: f64, shown: Value) -> bool;
    /// Capture a presented value.
    fn begin_hold(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        property: Property,
        presented: Value,
        now: f64,
    ) -> Result<Option<HoldStart>, EngineError>;
    /// Move a hold.
    fn update_hold(&mut self, serial: u64, value: Value, now: f64) -> Result<bool, EngineError>;
    /// Capture a translate and scale pair.
    fn begin_transform_hold(
        &mut self,
        node: u64,
        values: [Value; 2],
        now: f64,
    ) -> Result<Option<TransformHold>, EngineError>;
    /// Move a translate and scale pair.
    fn update_transform_hold(
        &mut self,
        pair: TransformHold,
        values: [Value; 2],
        now: f64,
    ) -> Result<bool, EngineError>;
    /// Synchronize, then take a transform target's newest authored values.
    fn synchronize_transform(&mut self, kernel: &Kernel, target: NodeKey, now: f64)
        -> Vec<Lowered>;
    /// Release or cancel a hold.
    fn end_hold(&mut self, serial: u64, end: HoldEnd, now: f64) -> Result<bool, EngineError>;
    /// Take the tree at boot as it is.
    fn adopt(&mut self, kernel: &Kernel, views: &[ViewId]);
    /// Synchronize accepted receipts while holds still own presentation.
    fn synchronize(
        &mut self,
        kernel: &Kernel,
        receipts: &[CommitReceipt],
        now: f64,
    ) -> Vec<Lowered>;
    /// Synchronize and lower changed properties once.
    fn commit(&mut self, kernel: &Kernel, receipts: &[CommitReceipt], now: f64) -> Vec<Lowered>;
    /// Lower what changed at the current clock.
    fn lower_current(&mut self, kernel: &Kernel) -> Vec<Lowered>;
    /// Mark whether `view` is visible on screen for offscreen infinite-animation culling (`LLP 1214.001` D1).
    fn set_visible(&mut self, kernel: &Kernel, view: ViewId, visible: bool);
    /// Whether `view` is currently marked visible (defaults to `true`).
    fn is_visible(&self, kernel: &Kernel, view: ViewId) -> bool;
    /// Enable or disable session-scoped reduced-motion stillness (`LLP 1214.001` D3).
    fn set_still(&mut self, still: bool);
    /// Whether session-scoped reduced-motion stillness is active.
    fn is_still(&self) -> bool;
    /// Observe a target change with an explicit [`LayoutCause`] and lower any resulting spring updates (`LLP 1214.001` D2).
    fn observe_layout_cause(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        property: Property,
        value: Value,
        cause: LayoutCause,
        now: f64,
    ) -> Result<Vec<Lowered>, EngineError>;
    /// Borrows the session-scoped [`GestureRuntime`] when motion is linked (`LLP 1215.001`, zero-cost on [`Still`]).
    fn linked_gestures(&self) -> Option<&GestureRuntime>;
    /// Mutably borrows [`Springs`] when motion is linked (`LLP 1215.001`, zero-cost on [`Still`]).
    fn linked_springs_mut(&mut self) -> Option<&mut Springs>;
}

impl dyn Motion + '_ {
    /// The spring engine, for inspection: presentation values as the page
    /// shows them. Only an artifact that links motion has one.
    pub fn engine(&self) -> &Engine {
        self.linked_engine().expect("this artifact links motion")
    }
}

/// Motion in an artifact that doesn't link it: no springs and no holds.
/// Admission (LLP 1047 D6) keeps a plan that needs them off such an artifact;
/// the clock still follows the commits.
#[derive(Debug, Default)]
pub struct Still {
    now: f64,
}

impl Motion for Still {
    fn now(&self) -> f64 {
        self.now
    }

    fn settle_time(&self) -> Option<f64> {
        None
    }

    fn linked_engine(&self) -> Option<&Engine> {
        None
    }

    #[cfg(test)]
    fn frame_compilations(&self) -> usize {
        0
    }

    fn playing_count(&self) -> usize {
        0
    }

    fn height_owner(&self) -> Option<(NodeKey, ViewId)> {
        None
    }

    fn set_height_owner(
        &mut self,
        _: &Kernel,
        view: Option<ViewId>,
    ) -> Result<Vec<Lowered>, &'static str> {
        view.map_or(Ok(Vec::new()), |_| Err("motion is not linked"))
    }

    fn hold_velocity(&self, _: u64, _: f64) -> Option<Value> {
        None
    }

    fn track_hold(&mut self, _: u64, _: f64, _: Value) -> bool {
        false
    }

    fn token(&self, _: u64) -> Option<HoldToken> {
        None
    }

    fn begin_hold(
        &mut self,
        _: &Kernel,
        _: ViewId,
        _: Property,
        _: Value,
        _: f64,
    ) -> Result<Option<HoldStart>, EngineError> {
        Ok(None)
    }

    fn update_hold(&mut self, _: u64, _: Value, _: f64) -> Result<bool, EngineError> {
        Ok(false)
    }

    fn begin_transform_hold(
        &mut self,
        _: u64,
        _: [Value; 2],
        _: f64,
    ) -> Result<Option<TransformHold>, EngineError> {
        Ok(None)
    }

    fn update_transform_hold(
        &mut self,
        _: TransformHold,
        _: [Value; 2],
        _: f64,
    ) -> Result<bool, EngineError> {
        Ok(false)
    }

    fn synchronize_transform(&mut self, _: &Kernel, _: NodeKey, now: f64) -> Vec<Lowered> {
        self.now = self.now.max(now);
        Vec::new()
    }

    fn end_hold(&mut self, _: u64, _: HoldEnd, _: f64) -> Result<bool, EngineError> {
        Ok(false)
    }

    fn adopt(&mut self, _: &Kernel, _: &[ViewId]) {}

    fn synchronize(&mut self, _: &Kernel, _: &[CommitReceipt], now: f64) -> Vec<Lowered> {
        self.now = self.now.max(now);
        Vec::new()
    }

    fn commit(&mut self, _: &Kernel, _: &[CommitReceipt], now: f64) -> Vec<Lowered> {
        self.now = self.now.max(now);
        Vec::new()
    }

    fn lower_current(&mut self, _: &Kernel) -> Vec<Lowered> {
        Vec::new()
    }

    fn set_visible(&mut self, _: &Kernel, _: ViewId, _: bool) {}

    fn is_visible(&self, _: &Kernel, _: ViewId) -> bool {
        true
    }

    fn set_still(&mut self, _: bool) {}

    fn is_still(&self) -> bool {
        false
    }

    fn observe_layout_cause(
        &mut self,
        _: &Kernel,
        _: ViewId,
        _: Property,
        _: Value,
        _: LayoutCause,
        now: f64,
    ) -> Result<Vec<Lowered>, EngineError> {
        self.now = self.now.max(now);
        Ok(Vec::new())
    }

    fn linked_gestures(&self) -> Option<&GestureRuntime> {
        None
    }

    fn linked_springs_mut(&mut self) -> Option<&mut Springs> {
        None
    }
}

/// The spring engine, for an entry that links motion (`exact-web-capabilities`
/// registers it). Nothing else names it, so an artifact without motion
/// carries none of it.
pub fn springs() -> Box<dyn Motion> {
    Box::new(Springs::new())
}

/// The web host's spring evaluator: one engine, sampled at commits.
#[derive(Debug, Default)]
pub struct Springs {
    engine: Engine,
    holds: BTreeMap<u64, HoldToken>,
    #[cfg(test)]
    frame_compilations: usize,
    /// Compare fixed-size curve identity before compiling browser keyframes.
    playing: BTreeMap<(u64, Property), (SpringDescriptor, f64)>,
    /// One explicit trial owner, bound to its arena generation. Unsupported
    /// styles retire its slot; a later eligible style can adopt it again.
    height_owner: Option<(NodeKey, ViewId)>,
    /// Multi-owner height nodes adopted by Gesture Programs (`LLP 1215.001` D3/D4).
    height_program_nodes: BTreeMap<NodeKey, ViewId>,
    /// Auto-wired `gesture="..."` DSL programs keyed by `motion_node(node.key)` (`LLP 1215.002`).
    gesture_dsls: BTreeMap<u64, (String, Vec<ProgramId>)>,
    /// Session-scoped Gesture Program runtime (`LLP 1215.001`).
    gestures: GestureRuntime,
}

impl Springs {
    /// Empty, at clock zero. The browser runs every CSS animation from the
    /// page's `@keyframes` (LLP 1055 D7), so the engine only tracks them.
    pub fn new() -> Springs {
        let mut springs = Springs::default();
        springs.engine.set_lowered(true);
        springs
    }

    fn retire_height(&mut self, key: NodeKey, view: ViewId, out: &mut Vec<Lowered>) {
        let node = motion_node(key);
        let removed = self.engine.remove_property(node, Property::Height);
        self.playing.remove(&(node, Property::Height));
        if removed {
            out.push(Lowered::Retire {
                view,
                property: Property::Height,
            });
        }
    }

    fn reconcile_height(&mut self, kernel: &Kernel, out: &mut Vec<Lowered>) {
        if let Some((key, view)) = self.height_owner {
            let sync = kernel.height_motion_sync(key);
            if !sync.retired.is_empty() {
                self.retire_height(key, view, out);
            }
            let applied = sync.apply(&mut self.engine);
            debug_assert!(applied.is_ok(), "height target is validated kernel input");
            if kernel.node_by_key(key).is_none() {
                self.height_owner = None;
            }
        }
        let prog_keys: Vec<(NodeKey, ViewId)> = self
            .height_program_nodes
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect();
        for (key, view) in prog_keys {
            if self.height_owner.is_some_and(|(ok, _)| ok == key) {
                continue;
            }
            let sync = kernel.height_motion_sync(key);
            if !sync.retired.is_empty() {
                self.retire_height(key, view, out);
            }
            let applied = sync.apply(&mut self.engine);
            debug_assert!(applied.is_ok(), "height target is validated kernel input");
            if kernel.node_by_key(key).is_none() {
                self.height_program_nodes.remove(&key);
            }
        }
    }

    /// Registers a [`GestureProgram`] on `view`, mapping `ViewId` to `motion_node(node.key)`
    /// and adopting multi-owner `Property::Height` slots when bound (`LLP 1215.001` D4).
    pub fn register_gesture_program(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        program: GestureProgram,
    ) -> Result<ProgramId, GestureError> {
        let node = kernel.node(view).ok_or(GestureError::UnknownGesture)?;
        let mnode = motion_node(node.key);
        let mapped = program.with_node(mnode);
        let binds_height = matches!(
            &mapped,
            GestureProgram::Single(s) if s.property == Property::Height
        );
        if binds_height {
            let sync = kernel.height_motion_sync(node.key);
            if sync.changes.is_empty() && self.engine.value(mnode, Property::Height).is_none() {
                // Fall back to explicit initial_value if provided; otherwise require numeric height.
                if matches!(
                    &mapped,
                    GestureProgram::Single(s) if s.initial_value.is_none()
                ) {
                    return Err(GestureError::UnobservedSlot {
                        node: mnode,
                        property: Property::Height,
                    });
                }
            } else {
                let _ = sync.apply(&mut self.engine);
            }
        }
        let pid = self.gestures.register(mapped)?;
        if binds_height {
            self.height_program_nodes.insert(node.key, view);
        }
        Ok(pid)
    }

    /// Parses and registers a validated `gesture="..."` DSL string on `view`,
    /// adopting multi-owner `Property::Height` slots when bound (`LLP 1215.002`).
    pub fn register_gesture_dsl(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        dsl: &str,
    ) -> Result<Vec<ProgramId>, GestureError> {
        let node = kernel.node(view).ok_or(GestureError::UnknownGesture)?;
        let mnode = motion_node(node.key);
        if dsl.contains("height") {
            let sync = kernel.height_motion_sync(node.key);
            if !sync.changes.is_empty() {
                let _ = sync.apply(&mut self.engine);
            }
            self.height_program_nodes.insert(node.key, view);
        }
        self.gestures.register_dsl(mnode, dsl)
    }

    fn sync_gesture_dsl_for_view(&mut self, kernel: &Kernel, view: ViewId) {
        let Some(node) = kernel.node(view) else {
            return;
        };
        let mnode = motion_node(node.key);
        let dsl = node
            .props
            .str(exact_kernel::PropId::Dataset)
            .filter(|raw| raw.contains("\"exact-gesture\""))
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|val| val.get("exact-gesture")?.as_str().map(str::to_string));
        match dsl {
            Some(dsl) => {
                if self
                    .gesture_dsls
                    .get(&mnode)
                    .is_some_and(|(prev, _)| prev == &dsl)
                {
                    return;
                }
                if let Some((_, old_ids)) = self.gesture_dsls.remove(&mnode) {
                    for pid in old_ids {
                        let _ = self.gestures.unregister(pid, &mut self.engine);
                    }
                }
                if let Ok(ids) = self.register_gesture_dsl(kernel, view, &dsl) {
                    self.gesture_dsls.insert(mnode, (dsl, ids));
                }
            }
            None => {
                if let Some((_, old_ids)) = self.gesture_dsls.remove(&mnode) {
                    for pid in old_ids {
                        let _ = self.gestures.unregister(pid, &mut self.engine);
                    }
                }
            }
        }
    }

    /// Unregisters a [`GestureProgram`] and lowers any resulting spring changes.
    pub fn remove_gesture_program(
        &mut self,
        kernel: &Kernel,
        id: ProgramId,
    ) -> (Vec<GestureProgramEvent>, Vec<Lowered>) {
        let events = self.gestures.unregister(id, &mut self.engine);
        let lowered = self.lower_current(kernel);
        (events, lowered)
    }

    /// Computes the 6-bit CSS [`TouchAction`] bitmask for `view`.
    pub fn gesture_touch_action(&self, kernel: &Kernel, view: ViewId) -> TouchAction {
        let Some(node) = kernel.node(view) else {
            return TouchAction::AUTO;
        };
        self.gestures.touch_action_for_node(motion_node(node.key))
    }

    /// Steps one pointer sample through [`GestureRuntime`], cancelling browser WAAPI springs
    /// on `Began` and lowering any newly started springs on release/cancel (`LLP 1215.001` D4).
    pub fn step_gesture_program(
        &mut self,
        kernel: &Kernel,
        sample: PointerSample,
        hit_views: &[ViewId],
    ) -> Result<(Vec<GestureProgramEvent>, Vec<Lowered>), GestureError> {
        let events = if sample.phase == PointerPhase::Down {
            let hit_nodes: Vec<u64> = hit_views
                .iter()
                .filter_map(|&v| kernel.node(v).map(|n| motion_node(n.key)))
                .collect();
            self.gestures
                .step_down(sample, &hit_nodes, &mut self.engine)?
        } else {
            self.gestures.step(sample, &mut self.engine)?
        };
        let lowered = self.lower_gesture_events(kernel, &events);
        Ok((events, lowered))
    }

    /// Advances active recognizer deadlines up to `now_s` and lowers resulting spring updates.
    pub fn advance_gesture_programs(
        &mut self,
        kernel: &Kernel,
        now_s: f64,
    ) -> Result<(Vec<GestureProgramEvent>, Vec<Lowered>), GestureError> {
        let events = self.gestures.advance(now_s, &mut self.engine)?;
        let lowered = self.lower_gesture_events(kernel, &events);
        Ok((events, lowered))
    }

    /// Returns the earliest active recognizer deadline in seconds, or `None` when idle.
    pub fn gesture_next_deadline(&self) -> Option<f64> {
        self.gestures.next_deadline()
    }

    fn lower_gesture_events(
        &mut self,
        kernel: &Kernel,
        events: &[GestureProgramEvent],
    ) -> Vec<Lowered> {
        let mut out = Vec::new();
        for ev in events {
            match ev {
                GestureProgramEvent::Lifecycle {
                    node,
                    property,
                    kind: GestureEventKind::Began,
                    ..
                } => {
                    self.playing.remove(&(*node, *property));
                    if let Some(view) = self.view_of(kernel, *node) {
                        out.push(Lowered::Cancel {
                            view,
                            property: *property,
                        });
                    }
                }
                GestureProgramEvent::Present { node, property, .. } => {
                    self.playing.remove(&(*node, *property));
                }
                _ => {}
            }
        }
        out.extend(self.lower_current(kernel));
        out
    }

    fn view_of(&self, kernel: &Kernel, node: u64) -> Option<ViewId> {
        let key = NodeKey {
            index: node as u32,
            generation: (node >> 32) as u32,
        };
        kernel.node_by_key(key).map(|n| n.id)
    }
}

impl Motion for Springs {
    fn now(&self) -> f64 {
        self.engine.now()
    }

    fn settle_time(&self) -> Option<f64> {
        self.engine.settle_time()
    }

    fn linked_engine(&self) -> Option<&Engine> {
        Some(&self.engine)
    }

    #[cfg(test)]
    fn frame_compilations(&self) -> usize {
        self.frame_compilations
    }

    /// Number of property springs retained for the current mounted tree.
    fn playing_count(&self) -> usize {
        self.playing.len()
    }

    fn height_owner(&self) -> Option<(NodeKey, ViewId)> {
        self.height_owner
    }

    fn set_height_owner(
        &mut self,
        kernel: &Kernel,
        view: Option<ViewId>,
    ) -> Result<Vec<Lowered>, &'static str> {
        // Refuse before retiring the old owner or touching its clock/hold.
        let next = view
            .map(|view| {
                let node = kernel.node(view).ok_or("unknown height owner")?;
                // Registration is generational intent across temporary hidden
                // or unsupported styles; repeating it is still idempotent.
                if self.height_owner == Some((node.key, view)) {
                    return Ok::<_, &'static str>((node.key, view));
                }
                kernel
                    .height_target(node.key)
                    .ok_or("height owner is not an attached numeric box")?;
                Ok((node.key, view))
            })
            .transpose()?;
        if self.height_owner == next {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        if let Some((key, view)) = self.height_owner.take() {
            self.retire_height(key, view, &mut out);
        }
        self.height_owner = next;
        self.reconcile_height(kernel, &mut out);
        self.holds.retain(|_, token| self.engine.has_hold(*token));
        Ok(out)
    }

    fn hold_velocity(&self, serial: u64, now: f64) -> Option<Value> {
        self.engine.hold_velocity(self.token(serial)?, now)
    }

    fn track_hold(&mut self, serial: u64, now: f64, shown: Value) -> bool {
        self.token(serial)
            .is_some_and(|token| self.engine.track_hold(token, now, shown))
    }

    fn token(&self, serial: u64) -> Option<HoldToken> {
        self.holds
            .get(&serial)
            .copied()
            .filter(|t| self.engine.has_hold(*t))
    }

    fn begin_hold(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        property: Property,
        presented: Value,
        now: f64,
    ) -> Result<Option<HoldStart>, EngineError> {
        let Some(node) = kernel.node(view) else {
            return Ok(None);
        };
        if self.engine.value(motion_node(node.key), property).is_none() {
            return Ok(None);
        }
        validate_height_position(property, presented)?;
        let Some(start) =
            self.engine
                .begin_hold(motion_node(node.key), property, now, Some(presented))?
        else {
            return Ok(None);
        };
        self.holds.retain(|_, token| self.engine.has_hold(*token));
        self.holds.insert(start.token.serial(), start.token);
        // Even a curve crossing its target must be cancelled on takeover; a
        // same-clock release with new velocity must not hit the old dedup key.
        self.playing.remove(&(start.token.node(), property));
        Ok(Some(start))
    }

    fn update_hold(&mut self, serial: u64, value: Value, now: f64) -> Result<bool, EngineError> {
        let Some(token) = self.token(serial) else {
            return Ok(false);
        };
        validate_height_position(token.property(), value)?;
        self.engine.update_hold(token, now, value)
    }

    fn begin_transform_hold(
        &mut self,
        node: u64,
        values: [Value; 2],
        now: f64,
    ) -> Result<Option<TransformHold>, EngineError> {
        let Some(pair) = self.engine.begin_transform_hold(node, now, Some(values))? else {
            return Ok(None);
        };
        self.holds.retain(|_, token| self.engine.has_hold(*token));
        for start in [pair.translate(), pair.scale()] {
            self.holds.insert(start.token.serial(), start.token);
            self.playing.remove(&(node, start.token.property()));
        }
        Ok(Some(pair))
    }

    fn update_transform_hold(
        &mut self,
        pair: TransformHold,
        values: [Value; 2],
        now: f64,
    ) -> Result<bool, EngineError> {
        self.engine.update_transform_hold(pair, now, values)
    }

    fn synchronize_transform(
        &mut self,
        kernel: &Kernel,
        target: NodeKey,
        now: f64,
    ) -> Vec<Lowered> {
        let out = self.synchronize(kernel, &[], now);
        if let Some(node) = kernel.node_by_key(target) {
            let key = motion_node(target);
            let sync = MotionSync {
                transitions: vec![(key, transitions(node.style))],
                changes: targets(node.style)
                    .into_iter()
                    .filter(|(property, _)| {
                        matches!(property, Property::Translate | Property::Scale)
                    })
                    .map(|(property, value)| Change {
                        node: key,
                        property,
                        value,
                        velocity: None,
                    })
                    .collect(),
                ..Default::default()
            };
            let applied = sync.apply(&mut self.engine);
            debug_assert!(applied.is_ok(), "validated transform authoring");
        }
        out
    }

    fn end_hold(&mut self, serial: u64, end: HoldEnd, now: f64) -> Result<bool, EngineError> {
        let Some(token) = self.token(serial) else {
            return Ok(false);
        };
        let accepted = self.engine.end_hold(token, now, end)?;
        if accepted {
            self.holds.remove(&serial);
        }
        Ok(accepted)
    }

    /// Tell the engine about nodes that exist before any commit it saw —
    /// the tree at boot. Their values are taken as-is (there is no
    /// before-change style, so nothing transitions).
    fn adopt(&mut self, kernel: &Kernel, views: &[ViewId]) {
        let mut sync = MotionSync::default();
        for id in views {
            let Some(node) = kernel.node(*id) else {
                continue;
            };
            // Every row a commit would sync, the `animation` row too: a boot
            // node's animation starts at the boot, not at its first update
            // (which would find no animation and start one then).
            kernel.motion_sync_node(node.key, &mut sync);
        }
        let applied = sync.apply(&mut self.engine);
        debug_assert!(applied.is_ok(), "kernel rows are always valid engine input");
        let _ = self.engine.frame();
        for id in views {
            self.sync_gesture_dsl_for_view(kernel, *id);
        }
    }

    /// Synchronize an accepted receipt while existing holds still own presentation.
    /// Retirement ops are returned, but dirty frames remain for one common lowering.
    fn synchronize(
        &mut self,
        kernel: &Kernel,
        receipts: &[CommitReceipt],
        now: f64,
    ) -> Vec<Lowered> {
        let now = now.max(self.engine.now());
        let seek = self.engine.advance(now);
        debug_assert!(seek.is_ok(), "the clock never runs backwards here");
        // @ref LLP 1057.003 D4 — the browser gives a consumer a fresh CSS
        // animation for changes the kernel records on other nodes (an
        // ancestor's `display`, a move) as well as for its own rows and its
        // name's resolution, so while any node bears a timeline every commit
        // is followed; pages without one never are.
        let mut timelines = !receipts.is_empty() && kernel.has_timelines();
        for receipt in receipts {
            let sync = kernel.motion_sync(receipt);
            // Engine::remove also erases dirty entries, so frame() will never
            // mention these nodes again. Retire ownership directly, without
            // scanning springs belonging to other mounted rows.
            for node in &sync.removed {
                self.gesture_dsls.remove(node);
                let _ = self.gestures.detach_node(*node, &mut self.engine);
                for property in Property::ALL {
                    self.playing.remove(&(*node, property));
                }
            }
            // Before it applies: the last consumer, unbound here, was bound.
            timelines |= sync.timelines.iter().any(|(node, source, binding)| {
                source.is_some() || binding.is_some() || self.engine.timeline_bound(*node)
            });
            let applied = sync.apply(&mut self.engine);
            debug_assert!(applied.is_ok(), "kernel rows are always valid engine input");
            for key in receipt.created.iter().chain(&receipt.touched) {
                if let Some(node) = kernel.node_by_key(*key) {
                    self.sync_gesture_dsl_for_view(kernel, node.id);
                }
            }
        }
        let mut out = Vec::new();
        if timelines {
            out.push(Lowered::Timelines);
        }
        // Ancestor hide/detach does not touch the owner's receipt key. This
        // checks only its ancestor path, never all mounted numeric heights.
        self.reconcile_height(kernel, &mut out);
        self.holds.retain(|_, token| self.engine.has_hold(*token));
        out
    }

    /// Synchronize and lower changed properties once at a commit/input boundary.
    fn commit(&mut self, kernel: &Kernel, receipts: &[CommitReceipt], now: f64) -> Vec<Lowered> {
        let now = now.max(self.engine.now());
        let mut out = self.synchronize(kernel, receipts, now);
        out.extend(self.lower_current(kernel));
        out
    }

    // Stale photo cleanup may lower surviving old tokens at the existing clock,
    // but must neither seek time nor import unrelated targets/owner changes.
    fn lower_current(&mut self, kernel: &Kernel) -> Vec<Lowered> {
        let now = self.engine.now();
        let mut out = Vec::new();
        for p in self.engine.frame() {
            let key = (p.node, p.property);
            let Some(view) = self.view_of(kernel, p.node) else {
                self.playing.remove(&key);
                continue;
            };
            if self.engine.is_held(p.node, p.property) {
                self.playing.remove(&key);
                continue;
            }
            match self.engine.spring_descriptor(p.node, p.property) {
                Some(descriptor) => {
                    if self.playing.get(&key).map(|(d, _)| d) == Some(&descriptor) {
                        continue;
                    }
                    #[cfg(test)]
                    {
                        self.frame_compilations += 1;
                    }
                    let frames = self
                        .engine
                        .spring_frames(p.node, p.property)
                        .expect("a running spring descriptor has frames");
                    self.playing
                        .insert(key, (descriptor, frames.start + frames.duration));
                    out.push(Lowered::Start {
                        view,
                        property: p.property,
                        at: now,
                        delay: (frames.start - now).max(0.0),
                        duration: frames.duration,
                        values: frames.values,
                    });
                }
                None => {
                    // A cancelled spring can have the same target. Until its
                    // end, its browser frames would keep overriding the style.
                    if let Some((previous, end)) = self.playing.remove(&key) {
                        if now < end || p.value != previous.target {
                            out.push(Lowered::Cancel {
                                view,
                                property: p.property,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    fn set_visible(&mut self, kernel: &Kernel, view: ViewId, visible: bool) {
        if let Some(node) = kernel.node(view) {
            self.engine.set_visible(motion_node(node.key), visible);
        }
    }

    fn is_visible(&self, kernel: &Kernel, view: ViewId) -> bool {
        kernel
            .node(view)
            .map_or(true, |node| self.engine.is_visible(motion_node(node.key)))
    }

    fn set_still(&mut self, still: bool) {
        self.engine.set_still(still);
    }

    fn is_still(&self) -> bool {
        self.engine.is_still()
    }

    fn observe_layout_cause(
        &mut self,
        kernel: &Kernel,
        view: ViewId,
        property: Property,
        value: Value,
        cause: LayoutCause,
        now: f64,
    ) -> Result<Vec<Lowered>, EngineError> {
        let now = now.max(self.engine.now());
        self.engine.advance(now)?;
        let Some(node) = kernel.node(view) else {
            return Ok(Vec::new());
        };
        self.engine.observe_with_cause(
            Change {
                node: motion_node(node.key),
                property,
                value,
                velocity: None,
            },
            cause,
        )?;
        Ok(self.lower_current(kernel))
    }

    fn linked_gestures(&self) -> Option<&GestureRuntime> {
        Some(&self.gestures)
    }

    fn linked_springs_mut(&mut self) -> Option<&mut Springs> {
        Some(self)
    }
}

// Native projection uses f32 CSS lengths. Reject malformed external positions
// before advancing the clock; signed velocities/internal curve samples remain
// unrestricted, and the DOM alone clamps a negative displayed height to zero.
pub(super) fn validate_height_position(
    property: Property,
    value: Value,
) -> Result<(), EngineError> {
    if property != Property::Height {
        return Ok(());
    }
    if !value.x.is_finite() || !value.y.is_finite() {
        return Err(EngineError::NonFinite);
    }
    if value.y != 0.0 || value.x < 0.0 || value.x > f32::MAX as f64 {
        return Err(EngineError::InvalidValueShape);
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use exact_runner::{DataError, DataSource, Event, Value as DataValue};

    struct NoData;
    impl DataSource for NoData {
        fn query(&mut self, name: &str, _: &[DataValue]) -> Result<DataValue, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
    }

    #[test]
    fn hold_moves_do_not_recompile_unchanged_springs() {
        crate::link::link_for_tests();
        let mut source = String::from("component App\n  state big = false\n  action toggle\n    big = not big\n  view\n    column\n      button press=toggle testId=\"toggle\"\n        text \"Toggle\"\n      text \"Held\" testId=\"held\" transition=\"translate -exact-spring(180, 12, 1)\"\n");
        for _ in 0..32 {
            source.push_str("      text \"Moving\" scale=(big ? 1.5 : 1) opacity=(big ? 0.5 : 1) transition=\"scale -exact-spring(180, 12, 1), opacity -exact-spring(180, 12, 1)\"\n");
        }
        let (mut host, _) = crate::Host::boot(
            &contract::compile(&source).unwrap().encode(),
            NoData,
            Default::default(),
            "/",
        )
        .unwrap();
        let id = |host: &crate::Host<NoData>, name| {
            let kernel = host.runner().kernel();
            kernel
                .node_by_key(kernel.find_by_test_id(name)[0])
                .unwrap()
                .id
        };
        let toggle = id(&host, "toggle");
        let row = id(&host, "held");
        host.dispatch_at(toggle, Event::Press, 0.0);
        assert_eq!(host.springs().frame_compilations(), 64);
        let (hold, _) = host
            .begin_hold(row, Property::Translate, Value::new(80.0, 0.0), 1.0)
            .unwrap()
            .unwrap();
        for step in 2..102 {
            let batch = host
                .update_hold(
                    hold.token.serial(),
                    Value::new(80.0 + f64::from(step), 0.0),
                    f64::from(step),
                )
                .unwrap()
                .unwrap();
            assert!(!batch.contains("\"op\":\"animate\""));
        }
        assert_eq!(
            host.springs().frame_compilations(),
            64,
            "100 input samples must not rebuild the 64 unrelated curves"
        );
        host.end_hold(
            hold.token.serial(),
            HoldEnd::Release {
                velocity: Value::new(-20.0, 0.0),
            },
            101.0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(host.springs().frame_compilations(), 65);
        let (caught, _) = host
            .begin_hold(row, Property::Translate, Value::new(181.0, 0.0), 101.0)
            .unwrap()
            .unwrap();
        host.end_hold(
            caught.token.serial(),
            HoldEnd::Release {
                velocity: Value::new(30.0, 0.0),
            },
            101.0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            host.springs().frame_compilations(),
            66,
            "same-clock rebegin/release with a new velocity compiles once"
        );
    }

    #[test]
    fn visibility_stillness_and_environment_layout_cause_wiring() {
        crate::link::link_for_tests();
        let source = "component App\n  view\n    column\n      text \"Box\" testId=\"box\" transition=\"translate -exact-spring(180, 12, 1)\"\n";
        let plan = contract::compile(source).unwrap().encode();
        let (mut host, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let (other, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let kernel = host.runner().kernel();
        let view = kernel
            .node_by_key(kernel.find_by_test_id("box")[0])
            .unwrap()
            .id;

        // Environment layout shift snaps cleanly without compiling spring keyframes.
        let batch = host
            .observe_layout_cause(
                view,
                Property::Translate,
                Value::new(120.0, 0.0),
                LayoutCause::Environment,
                100.0,
            )
            .unwrap();
        assert!(!batch.contains("\"op\":\"animate\""));
        assert_eq!(host.springs().frame_compilations(), 0);

        // Visibility and session-scoped stillness stay isolated to this host.
        assert!(host.is_view_visible(view));
        host.set_view_visible(view, false);
        assert!(!host.is_view_visible(view));
        host.set_view_visible(view, true);
        assert!(host.is_view_visible(view));

        host.set_motion_still(true);
        assert!(host.is_motion_still());
        assert!(!other.is_motion_still());
    }

    #[test]
    fn gesture_program_node_key_resolution_cancel_on_catch_and_still_zero_cost() {
        crate::link::link_for_tests();
        let source = "component App\n  state moved = false\n  action go\n    moved = not moved\n  view\n    column\n      button press=go testId=\"go\"\n        text \"Go\"\n      text \"Sheet\" testId=\"sheet\" translate=(moved ? \"0px 300px\" : \"0px 0px\") transition=\"translate -exact-spring(180, 12, 1)\"\n";
        let plan = contract::compile(source).unwrap().encode();
        let (mut host, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let view_of = |h: &crate::Host<NoData>, name| {
            let k = h.runner().kernel();
            k.node_by_key(k.find_by_test_id(name)[0]).unwrap().id
        };
        let go = view_of(&host, "go");
        let sheet = view_of(&host, "sheet");

        let pid = host
            .register_gesture_program(
                sheet,
                GestureProgram::sheet_detents(0, Property::Translate, vec![0.0, 300.0], 0.2),
            )
            .expect("register detent sheet via ViewId -> motion_node(NodeKey)");
        assert_eq!(
            host.gesture_touch_action(sheet).as_css(),
            "pan-x pinch-zoom"
        );

        // Trigger a spring in flight via action commit, then catch it mid-flight via GestureProgram.
        host.dispatch_at(go, Event::Press, 0.0);
        assert!(host.springs().frame_compilations() >= 1);

        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Down, 50.0, 100.0, 0.08),
            &[sheet],
        )
        .unwrap();
        let (began_evs, began_batch) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Move, 50.0, 112.0, 0.09),
                &[],
            )
            .unwrap();
        assert!(
            began_evs
                .iter()
                .any(|e| matches!(e, GestureProgramEvent::Present { program_id, .. } if *program_id == pid)),
            "expected live Present event on Began"
        );
        assert!(
            began_batch.contains("\"op\":\"animate\"") && began_batch.contains("\"values\":[]"),
            "catching an active spring must emit Lowered::Cancel in DOM batch: {began_batch}"
        );

        let (end_evs, end_batch) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Up, 50.0, 112.0, 0.12),
                &[],
            )
            .unwrap();
        assert!(end_evs.iter().any(|e| matches!(
            e,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Ended,
                committed_target: Some(_),
                ..
            }
        )));
        assert!(
            end_batch.contains("\"op\":\"animate\""),
            "releasing GestureProgram must lower spring frames into DOM batch"
        );

        // Verify Still stays 100% zero-cost and returns None for gesture links.
        let mut still = Still::default();
        assert!(still.linked_gestures().is_none());
        assert!(still.linked_springs_mut().is_none());
        assert_eq!(std::mem::size_of::<Still>(), std::mem::size_of::<f64>());
    }

    #[test]
    fn gesture_program_multi_owner_height_adoption_and_kernel_detach() {
        crate::link::link_for_tests();
        let source = "component App\n  state show = true\n  action hide\n    show = false\n  view\n    column\n      button press=hide testId=\"hide\"\n        text \"Hide\"\n      if show\n        column testId=\"p1\" height=200\n          text \"Panel 1\"\n      column testId=\"p2\" height=240\n        text \"Panel 2\"\n";
        let plan = contract::compile(source).unwrap().encode();
        let (mut host, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let view_of = |h: &crate::Host<NoData>, name| {
            let k = h.runner().kernel();
            k.node_by_key(k.find_by_test_id(name)[0]).unwrap().id
        };
        let hide = view_of(&host, "hide");
        let p1 = view_of(&host, "p1");
        let p2 = view_of(&host, "p2");

        // Register TWO independent height_drag programs in the same session (no single-owner cap!).
        host.register_gesture_program(
            p1,
            GestureProgram::height_drag(0, 100.0, 400.0, vec![120.0, 300.0]),
        )
        .expect("adopt height for p1");
        host.register_gesture_program(
            p2,
            GestureProgram::height_drag(0, 100.0, 400.0, vec![120.0, 300.0]),
        )
        .expect("adopt height for p2 simultaneously");

        // Start dragging both panels simultaneously.
        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Down, 40.0, 200.0, 0.0),
            &[p1],
        )
        .unwrap();
        host.step_gesture_program(
            PointerSample::new(2, PointerPhase::Down, 240.0, 200.0, 0.01),
            &[p2],
        )
        .unwrap();
        let (evs1, _) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Move, 40.0, 180.0, 0.02),
                &[],
            )
            .unwrap();
        let (evs2, _) = host
            .step_gesture_program(
                PointerSample::new(2, PointerPhase::Move, 240.0, 180.0, 0.03),
                &[],
            )
            .unwrap();
        assert!(evs1.iter().any(|e| matches!(
            e,
            GestureProgramEvent::Present {
                property: Property::Height,
                ..
            }
        )));
        assert!(evs2.iter().any(|e| matches!(
            e,
            GestureProgramEvent::Present {
                property: Property::Height,
                ..
            }
        )));

        // Unmount p1 via kernel commit mid-drag: Springs::synchronize detaches p1 cleanly while p2 keeps dragging!
        host.dispatch_at(hide, Event::Press, 40.0);
        let (post_p1, _) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Move, 40.0, 140.0, 0.05),
                &[],
            )
            .unwrap();
        assert!(
            post_p1.is_empty(),
            "destroyed p1 must be detached and emit no further events"
        );
        let (post_p2, _) = host
            .step_gesture_program(
                PointerSample::new(2, PointerPhase::Move, 240.0, 140.0, 0.06),
                &[],
            )
            .unwrap();
        assert!(
            post_p2.iter().any(|e| matches!(
                e,
                GestureProgramEvent::Present {
                    property: Property::Height,
                    ..
                }
            )),
            "surviving p2 height drag must continue unaffected"
        );
    }

    #[test]
    fn gesture_program_auto_wires_contract_gesture_attr() {
        crate::link::link_for_tests();
        crate::link::link(crate::link::Linked {
            dataset: Some(crate::document::dataset),
            ..crate::link::linked()
        });
        let source = "component App\n  state open = true\n  action toggle\n    open = not open\n  view\n    column\n      button press=toggle testId=\"toggle\"\n        text \"Toggle\"\n      if open\n        column testId=\"sheet\" translate=\"0px 0px\" transition=\"translate -exact-spring(180, 12, 1)\" gesture=\"detents(translate, 0, 300, 600, resistance=0.2)\"\n          text \"Sheet\"\n      column testId=\"yielding\" gesture=\"detents(translate, 0, 300, scroll=yield)\"\n        text \"Yield\"\n";
        let compiled = contract::compile(source).expect("compile contract");
        assert!(exact_runner::uses(&compiled).has(exact_runner::Capability::Motion));
        let plan = compiled.encode();
        let (mut host, _) = crate::Host::boot(&plan, NoData, Default::default(), "/").unwrap();
        let view_of = |h: &crate::Host<NoData>, name| {
            let k = h.runner().kernel();
            k.node_by_key(k.find_by_test_id(name)[0]).unwrap().id
        };
        let sheet = view_of(&host, "sheet");
        let yielding = view_of(&host, "yielding");
        let toggle = view_of(&host, "toggle");

        // Auto-wired on Host::boot without any manual register_gesture_program call!
        assert_eq!(
            host.gesture_touch_action(sheet).as_css(),
            "pan-x pinch-zoom"
        );
        assert_eq!(host.gesture_touch_action(yielding).as_css(), "auto");
        host.step_gesture_program(
            PointerSample::new(1, PointerPhase::Down, 50.0, 0.0, 0.0),
            &[sheet],
        )
        .unwrap();
        let (mv, _) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Move, 50.0, 16.0, 0.01),
                &[],
            )
            .unwrap();
        assert!(mv
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Present { .. })));
        let (mv2, _) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Move, 50.0, 330.0, 0.04),
                &[],
            )
            .unwrap();
        assert!(mv2
            .iter()
            .any(|e| matches!(e, GestureProgramEvent::Haptic(_))));
        let (up, batch) = host
            .step_gesture_program(
                PointerSample::new(1, PointerPhase::Up, 50.0, 330.0, 0.06),
                &[],
            )
            .unwrap();
        assert!(up.iter().any(|e| matches!(
            e,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Ended,
                committed_target: Some(v),
                ..
            } if (v.y - 600.0).abs() < 1e-6 || (v.y - 300.0).abs() < 1e-6
        )));
        assert!(
            batch.contains("\"animate\""),
            "expected spring batch: {batch}"
        );

        // Unmount via kernel commit: auto-detaches cleanly.
        host.dispatch_at(toggle, Event::Press, 100.0);
        assert_eq!(host.gesture_touch_action(sheet), TouchAction::AUTO);
    }
}
