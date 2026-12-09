use super::{ActivePointer, GestureLease, PlaytestSession};
use crate::types::{
    PlaytestAdapter, PlaytestError, ResetInputOutcome, MAX_GESTURE_ID_BYTES, MAX_RETIRED_GESTURES,
};
use exact_game_core::{
    data, Game, Inbound, InputEvent, InputKind, Owner, Player, Pointer, PointerPhase, Tick, ViewId,
};
use exact_game_data::OrderedSet;
use std::collections::BTreeSet;

impl<G: Game, A: PlaytestAdapter<G>> PlaytestSession<G, A> {
    fn validate_gesture_id(gesture_id: Option<&str>) -> Result<Option<&str>, PlaytestError> {
        match gesture_id {
            None => Ok(None),
            Some("") => Err(PlaytestError::InvalidGestureId("must be non-empty".into())),
            Some(id) if id.len() > MAX_GESTURE_ID_BYTES => Err(PlaytestError::InvalidGestureId(
                format!("length {} exceeds {MAX_GESTURE_ID_BYTES} bytes", id.len()),
            )),
            Some(id) => Ok(Some(id)),
        }
    }

    pub(crate) fn authorize_gesture<'a>(
        &self,
        player: Player,
        gesture_id: Option<&'a str>,
    ) -> Result<Option<&'a str>, PlaytestError> {
        let gid = Self::validate_gesture_id(gesture_id)?;
        if let Some(id) = gid {
            if self.retired_gestures.iter().any(|r| r == id) {
                return Err(PlaytestError::GestureRetired(id.to_string()));
            }
        }
        if let Some(active) = self.active_gestures.get(&player.0) {
            if gid != Some(active.id.as_str()) {
                return Err(PlaytestError::GestureOwned {
                    player: player.0,
                    owner: active.id.clone(),
                });
            }
        }
        Ok(gid)
    }

    fn retire_gesture_id(&mut self, id: String) {
        if self.retired_gestures.iter().any(|r| r == &id) {
            return;
        }
        if self.retired_gestures.len() >= MAX_RETIRED_GESTURES {
            self.retired_gestures.remove(0);
        }
        self.retired_gestures.push(id);
    }

    pub(crate) fn finish_self_completing_gesture(&mut self, player: Player, gid: Option<&str>) {
        if let Some(id) = gid {
            if !self.active_gestures.contains_key(&player.0) {
                self.retire_gesture_id(id.to_string());
            }
        }
    }

    fn settle_gesture_if_empty(&mut self, player: Player) {
        let should_close = self
            .active_gestures
            .get(&player.0)
            .is_some_and(|g| g.held_actions.is_empty() && g.held_views.is_empty());
        if should_close {
            if let Some(lease) = self.active_gestures.remove(&player.0) {
                self.retire_gesture_id(lease.id);
            }
        }
    }

    fn record_action_hold(&mut self, player: Player, gid: Option<&str>, action: &str) {
        if let Some(id) = gid {
            if let Some(lease) = self.active_gestures.get_mut(&player.0) {
                lease.held_actions.insert(action.to_string());
            } else {
                let mut held_actions = BTreeSet::new();
                held_actions.insert(action.to_string());
                self.active_gestures.insert(
                    player.0,
                    GestureLease {
                        id: id.to_string(),
                        held_actions,
                        held_views: BTreeSet::new(),
                    },
                );
            }
        }
    }

    fn release_action_hold(&mut self, player: Player, action: &str) {
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_actions.remove(action);
        }
        self.settle_gesture_if_empty(player);
    }

    pub(crate) fn record_pointer_hold(&mut self, player: Player, gid: Option<&str>, view: ViewId) {
        if let Some(id) = gid {
            if let Some(lease) = self.active_gestures.get_mut(&player.0) {
                lease.held_views.insert(view.0);
            } else {
                let mut held_views = BTreeSet::new();
                held_views.insert(view.0);
                self.active_gestures.insert(
                    player.0,
                    GestureLease {
                        id: id.to_string(),
                        held_actions: BTreeSet::new(),
                        held_views,
                    },
                );
            }
        }
    }

    fn release_pointer_hold(&mut self, player: Player, view: ViewId) {
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_views.remove(&view.0);
        }
        self.settle_gesture_if_empty(player);
    }

    pub fn press(
        &mut self,
        player: Player,
        action: impl Into<String>,
    ) -> Result<(), PlaytestError> {
        self.press_leased(player, action, None)
    }

    pub fn press_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let name = action.into();
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Pressed(name.clone()),
        })?;
        self.record_action_hold(player, gid.as_deref(), &name);
        Ok(())
    }

    pub fn release(
        &mut self,
        player: Player,
        action: impl Into<String>,
    ) -> Result<(), PlaytestError> {
        self.release_leased(player, action, None)
    }

    pub fn release_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let name = action.into();
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Released(name.clone()),
        })?;
        self.release_action_hold(player, &name);
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    /// Releases every action currently held by `player` (from authoritative `Sim::holding()`)
    /// in canonical sorted order.
    pub fn release_all(&mut self, player: Player) -> Result<usize, PlaytestError> {
        self.release_all_leased(player, None)
    }

    pub fn release_all_leased(
        &mut self,
        player: Player,
        gesture_id: Option<&str>,
    ) -> Result<usize, PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let actions = self.held_actions_for_player(player);
        let at = self.sim.tick();
        let events: Vec<InputEvent> = actions
            .iter()
            .map(|name| InputEvent {
                at,
                player,
                kind: InputKind::Released(name.clone()),
            })
            .collect();
        self.admit_events(events)?;
        if let Some(lease) = self.active_gestures.get_mut(&player.0) {
            lease.held_actions.clear();
        }
        self.settle_gesture_if_empty(player);
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(actions.len())
    }

    fn held_actions_for_player(&self, player: Player) -> Vec<String> {
        let mut held = OrderedSet::new();
        for ev in self.sim.holding() {
            if ev.player == player {
                if let InputKind::Pressed(name) = ev.kind {
                    held.insert(name);
                }
            }
        }
        held.iter().cloned().collect()
    }

    /// Cancels every active pointer for `player`, releases every held action, and retires
    /// any active gesture lease atomically (`LLP 1214.000` D1, D2).
    pub fn reset_input(&mut self, player: Player) -> Result<ResetInputOutcome, PlaytestError> {
        let at = self.sim.tick();
        let pointers: Vec<(ViewId, ActivePointer)> = self
            .active_pointers
            .iter()
            .filter_map(|((p, v), ap)| (*p == player.0).then_some((ViewId(*v), *ap)))
            .collect();
        let actions = self.held_actions_for_player(player);
        let mut events = Vec::with_capacity(pointers.len() + actions.len());
        for (view, ap) in &pointers {
            let ptr = make_pointer(
                *view,
                PointerPhase::Cancel,
                ap.pos_px[0],
                ap.pos_px[1],
                ap.view_size_px,
                ap.scale,
            )?;
            events.push(InputEvent {
                at,
                player,
                kind: InputKind::Pointer(ptr),
            });
        }
        for name in &actions {
            events.push(InputEvent {
                at,
                player,
                kind: InputKind::Released(name.clone()),
            });
        }
        self.admit_events(events)?;
        for (view, _) in &pointers {
            self.active_pointers.remove(&(player.0, view.0));
        }
        let retired_gesture = self.active_gestures.remove(&player.0).map(|lease| {
            let id = lease.id;
            self.retire_gesture_id(id.clone());
            id
        });
        Ok(ResetInputOutcome {
            canceled_pointers: pointers.len(),
            released_actions: actions.len(),
            retired_gesture,
        })
    }

    /// Queues `Pressed` at current tick and `Released` at `now + hold_ticks` (both with
    /// `enqueue: now`) so `Sim::hash()` and exported `Drive` stay identical mid-tap.
    pub fn tap(
        &mut self,
        player: Player,
        action: impl Into<String>,
        hold_ticks: u64,
    ) -> Result<(), PlaytestError> {
        self.tap_leased(player, action, hold_ticks, None)
    }

    pub fn tap_leased(
        &mut self,
        player: Player,
        action: impl Into<String>,
        hold_ticks: u64,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if hold_ticks == 0 || hold_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: hold_ticks,
                limit: self.max_step_budget,
            });
        }
        let name = action.into();
        let now = self.sim.tick();
        self.admit_events(vec![
            InputEvent {
                at: now,
                player,
                kind: InputKind::Pressed(name.clone()),
            },
            InputEvent {
                at: Tick(now.0.saturating_add(hold_ticks)),
                player,
                kind: InputKind::Released(name),
            },
        ])?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    pub fn axis(
        &mut self,
        player: Player,
        name: impl Into<String>,
        value: [f32; 2],
    ) -> Result<(), PlaytestError> {
        self.axis_leased(player, name, value, None)
    }

    pub fn axis_leased(
        &mut self,
        player: Player,
        name: impl Into<String>,
        value: [f32; 2],
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if !value[0].is_finite() || !value[1].is_finite() {
            return Err(PlaytestError::NonFiniteInput("axis"));
        }
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Axis(name.into(), value),
        })?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer(
        &mut self,
        player: Player,
        view: ViewId,
        phase: PointerPhase,
        x_px: f32,
        y_px: f32,
        view_size_px: [u32; 2],
        scale: f32,
    ) -> Result<(), PlaytestError> {
        self.pointer_leased(player, view, phase, x_px, y_px, view_size_px, scale, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer_leased(
        &mut self,
        player: Player,
        view: ViewId,
        phase: PointerPhase,
        x_px: f32,
        y_px: f32,
        view_size_px: [u32; 2],
        scale: f32,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let ptr = make_pointer(view, phase, x_px, y_px, view_size_px, scale)?;
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Pointer(ptr),
        })?;
        match phase {
            PointerPhase::Down => {
                self.active_pointers.insert(
                    (player.0, view.0),
                    ActivePointer {
                        pos_px: [x_px, y_px],
                        view_size_px,
                        scale,
                    },
                );
                self.record_pointer_hold(player, gid.as_deref(), view);
            }
            PointerPhase::Move => {
                if let Some(ap) = self.active_pointers.get_mut(&(player.0, view.0)) {
                    ap.pos_px = [x_px, y_px];
                    ap.view_size_px = view_size_px;
                    ap.scale = scale;
                }
            }
            PointerPhase::Up | PointerPhase::Cancel => {
                self.active_pointers.remove(&(player.0, view.0));
                self.release_pointer_hold(player, view);
                self.finish_self_completing_gesture(player, gid.as_deref());
            }
        }
        Ok(())
    }

    /// Clicks the visible screen pixel of `target` from the attached [`LookProvider`],
    /// refusing absent, offscreen, zero-extent, or `IdBuffer`-occluded owners.
    pub fn click_owner(
        &mut self,
        player: Player,
        target: &Owner,
        view: ViewId,
        hold_ticks: u64,
    ) -> Result<[f32; 2], PlaytestError> {
        self.click_owner_leased(player, target, view, hold_ticks, None)
    }

    pub fn click_owner_leased(
        &mut self,
        player: Player,
        target: &Owner,
        view: ViewId,
        hold_ticks: u64,
        gesture_id: Option<&str>,
    ) -> Result<[f32; 2], PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if hold_ticks == 0 || hold_ticks > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: hold_ticks,
                limit: self.max_step_budget,
            });
        }
        let snap = self.snapshot_looks(view)?;
        let Some(info) = crate::actionability::resolve_owner_actionability(&snap, target) else {
            return Err(PlaytestError::OwnerNotVisible(format!("{target:?}")));
        };
        if info.occluded {
            return Err(PlaytestError::OwnerOccluded {
                occluders: info.occluded_by,
            });
        }
        let pt = info
            .action_point_px
            .ok_or_else(|| PlaytestError::OwnerNotVisible(format!("{target:?} clipped empty")))?;
        self.enqueue_click(
            player,
            view,
            pt,
            snap.view_size_px,
            snap.view_scale,
            hold_ticks,
        )?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(pt)
    }

    fn enqueue_click(
        &mut self,
        player: Player,
        view: ViewId,
        pt: [f32; 2],
        view_size_px: [u32; 2],
        scale: f32,
        hold_ticks: u64,
    ) -> Result<(), PlaytestError> {
        let down = make_pointer(view, PointerPhase::Down, pt[0], pt[1], view_size_px, scale)?;
        let up = make_pointer(view, PointerPhase::Up, pt[0], pt[1], view_size_px, scale)?;
        let now = self.sim.tick();
        self.admit_events(vec![
            InputEvent {
                at: now,
                player,
                kind: InputKind::Pointer(down),
            },
            InputEvent {
                at: Tick(now.0.saturating_add(hold_ticks)),
                player,
                kind: InputKind::Pointer(up),
            },
        ])
    }

    /// Enqueues a deterministic linear pointer drag across `steps` ticks (`Down`, `Move`s, `Up`).
    #[allow(clippy::too_many_arguments)]
    pub fn drag(
        &mut self,
        player: Player,
        view: ViewId,
        from_px: [f32; 2],
        to_px: [f32; 2],
        steps: u64,
        view_size_px: [u32; 2],
        scale: f32,
    ) -> Result<(), PlaytestError> {
        self.drag_leased(
            player,
            view,
            from_px,
            to_px,
            steps,
            view_size_px,
            scale,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn drag_leased(
        &mut self,
        player: Player,
        view: ViewId,
        from_px: [f32; 2],
        to_px: [f32; 2],
        steps: u64,
        view_size_px: [u32; 2],
        scale: f32,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        if steps == 0 || steps > self.max_step_budget {
            return Err(PlaytestError::BudgetExceeded {
                requested: steps,
                limit: self.max_step_budget,
            });
        }
        let down = make_pointer(
            view,
            PointerPhase::Down,
            from_px[0],
            from_px[1],
            view_size_px,
            scale,
        )?;
        let up = make_pointer(
            view,
            PointerPhase::Up,
            to_px[0],
            to_px[1],
            view_size_px,
            scale,
        )?;
        let now = self.sim.tick();
        let mut events = Vec::with_capacity((steps as usize).saturating_add(1));
        events.push(InputEvent {
            at: now,
            player,
            kind: InputKind::Pointer(down),
        });
        for i in 1..steps {
            let t = (i as f64) / (steps as f64);
            let x =
                (f64::from(from_px[0]) + (f64::from(to_px[0]) - f64::from(from_px[0])) * t) as f32;
            let y =
                (f64::from(from_px[1]) + (f64::from(to_px[1]) - f64::from(from_px[1])) * t) as f32;
            let mv = make_pointer(view, PointerPhase::Move, x, y, view_size_px, scale)?;
            events.push(InputEvent {
                at: Tick(now.0.saturating_add(i)),
                player,
                kind: InputKind::Pointer(mv),
            });
        }
        events.push(InputEvent {
            at: Tick(now.0.saturating_add(steps)),
            player,
            kind: InputKind::Pointer(up),
        });
        self.admit_events(events)?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    pub fn message(
        &mut self,
        player: Player,
        topic: impl Into<String>,
        payload: Vec<u8>,
    ) -> Result<(), PlaytestError> {
        self.message_leased(player, topic, payload, None)
    }

    pub fn message_leased(
        &mut self,
        player: Player,
        topic: impl Into<String>,
        payload: Vec<u8>,
        gesture_id: Option<&str>,
    ) -> Result<(), PlaytestError> {
        let gid = self
            .authorize_gesture(player, gesture_id)?
            .map(str::to_string);
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player,
            kind: InputKind::Message(Inbound {
                topic: topic.into(),
                payload,
            }),
        })?;
        self.finish_self_completing_gesture(player, gid.as_deref());
        Ok(())
    }

    /// Updates the game's `Args` deterministically (including its declared `pause` field).
    pub fn set_args(&mut self, args: &G::Args) -> Result<(), PlaytestError> {
        let at = self.sim.tick();
        self.admit_event(InputEvent {
            at,
            player: Player(0),
            kind: InputKind::Arguments(data::encode(args)),
        })
    }
}

pub(crate) fn make_pointer(
    view: ViewId,
    phase: PointerPhase,
    x_px: f32,
    y_px: f32,
    view_size_px: [u32; 2],
    scale: f32,
) -> Result<Pointer, PlaytestError> {
    if !x_px.is_finite() || !y_px.is_finite() {
        return Err(PlaytestError::NonFiniteInput("pointer"));
    }
    if !scale.is_finite() || scale <= 0.0 {
        return Err(PlaytestError::InvalidScale(format!(
            "scale {scale} must be finite and > 0"
        )));
    }
    let scale64 = f64::from(scale);
    let sx = (f64::from(x_px) / scale64 * 64.0).round();
    let sy = (f64::from(y_px) / scale64 * 64.0).round();
    if sx < f64::from(i32::MIN)
        || sx > f64::from(i32::MAX)
        || sy < f64::from(i32::MIN)
        || sy > f64::from(i32::MAX)
    {
        return Err(PlaytestError::InvalidCoordinate(format!(
            "pointer ({x_px}, {y_px}) exceeds i32 1/64-pt range"
        )));
    }
    let vw = (f64::from(view_size_px[0]) / scale64 * 64.0).round();
    let vh = (f64::from(view_size_px[1]) / scale64 * 64.0).round();
    if !(0.0..=f64::from(u32::MAX)).contains(&vw) || !(0.0..=f64::from(u32::MAX)).contains(&vh) {
        return Err(PlaytestError::InvalidCoordinate(format!(
            "view_size {:?} exceeds u32 1/64-pt range",
            view_size_px
        )));
    }
    Ok(Pointer {
        position: [sx as i32, sy as i32],
        view_size: [vw as u32, vh as u32],
        view: view.0,
        phase,
        ray: None,
    })
}
