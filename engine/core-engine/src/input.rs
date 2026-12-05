use super::*;
use exact_plan::Value;

/// What a secure field's typed value is recorded as.
const MASKED: &str = "•••";

/// An event the core takes no input for is refused when it is posted, before its payload
/// is queued or read, and a wrapped event is refused as the event it wraps. A key or hover,
/// which no admitted plan receives, gets the verdict the current engine gives such input
/// with no receiver selected, at any length (`native.untaken-input` in the awaited record).
pub(super) fn refused_at_posting(event: &Event) -> Option<Verdict> {
    match event {
        Event::Shown { input, .. } => refused_at_posting(input),
        #[cfg(exact_native)]
        Event::Native {
            kind:
                exact_scene::NativeEvent::Key
                | exact_scene::NativeEvent::HoverEnter
                | exact_scene::NativeEvent::HoverLeave,
            ..
        } => Some(Verdict::WrongSession),
        #[cfg(exact_native)]
        Event::Submit { .. } => Some(Verdict::AppRefused),
        _ => None,
    }
}

/// Clear a secure field's captured value from the recorded cause and its turn's writes.
pub(super) fn mask(event: &mut Event, writes: &mut [Write]) {
    match event {
        Event::Text { text, .. } => text.clear(),
        Event::Shown { input, .. } => mask(input, &mut []),
        Event::Observed { record, value } => {
            record.value_offset = 0;
            record.value_count = 0;
            value.clear();
        }
        #[cfg(exact_native)]
        Event::Native { value, .. } => value.clear(),
        _ => {}
    }
    for write in writes {
        write.value = format!("\"{MASKED}\"");
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// The event types into a password field.
    pub(super) fn secure(&self, event: &Event) -> bool {
        let node = match event {
            Event::Text { node, .. } => *node,
            Event::Shown { input, .. } => return self.secure(input),
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::Key,
                ..
            } => target.node,
            #[cfg(exact_native)]
            Event::Observed { record, .. }
                if matches!(
                    exact_scene::Observed::of(record.kind),
                    Some(exact_scene::Observed::Value | exact_scene::Observed::Composition)
                ) =>
            {
                let mounted = self.session.as_ref().and_then(|s| {
                    s.shown_target(&self.numbers, record.node, record.node_generation)
                });
                if mounted.is_none() {
                    return true;
                }
                record.node
            }
            _ => return false,
        };
        let Some(session) = &self.session else {
            return false;
        };
        let id = self.numbers.resolve(&session.reader(), node);
        id.and_then(|id| self.sites.site(session.core(), id))
            .is_some_and(|(_, site)| secure(self.sites.control(site)))
    }

    /// Each text and input value in the node's subtree, in displayed order. A text node
    /// without a text binding contributes nothing; a password field's value is masked.
    pub(super) fn texts(&self, node: u32) -> Result<Vec<String>, Verdict> {
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let reader = session.reader();
        let root = self.numbers.resolve(&reader, node);
        use exact_core::scene_delta::TextQuery;
        reader
            .shown_texts(root, |id| match self.sites.site(session.core(), id) {
                Some((Kind::Text, _)) => session.role(id)?.0.then_some(TextQuery::Text),
                Some((Kind::Field, site)) => Some(TextQuery::Field {
                    mask: secure(self.sites.control(site)).then_some(MASKED),
                }),
                _ => None,
            })
            .map_err(|_| Verdict::AppRefused)
    }

    pub(super) fn drain(&mut self) {
        while self.run() != Verdict::Idle {}
    }

    /// A navigation's target: as a shown input's, but a link need not take input.
    #[cfg(exact_native)]
    pub(super) fn navigable(&self, target: Target) -> Option<exact_core::SlotId> {
        self.displayed(target, |scene, t| {
            let held = scene.header.revision;
            t.revision != 0
                && t.revision <= held
                && scene.item(t.node).is_some_and(|i| {
                    i.node.generation == t.generation
                        && i.node.flags & exact_scene::flag::DISABLED == 0
                })
                && !scene.inert(t.node)
        })
    }

    pub(super) fn displayed(
        &self,
        mut target: Target,
        accepts: impl Fn(&exact_scene::Snapshot, &Target) -> bool,
    ) -> Option<exact_core::SlotId> {
        let s = self.session.as_ref()?;
        let id = s.shown_target(&self.numbers, target.node, target.generation)?;
        if self.publication.recovering() || !accepts(&self.scene.snapshot(), &target) {
            return None;
        }
        if self.publication.dirty() && self.plan.router.is_some() {
            let tables = self.sites.project::<EDITS>(
                &s.style_reader(),
                &self.entries,
                &mut self.numbers.clone(),
            );
            #[cfg(exact_native)]
            {
                let mut producer = Producer::new(self.scene.session(), self.generation).ok()?;
                producer.walked(tables.ok()?.tables).ok()?;
                target.revision = producer.snapshot().header.revision;
                return accepts(producer.snapshot(), &target).then_some(id);
            }
            #[cfg(not(exact_native))]
            {
                let mut fresh = Scene::new(self.scene.session(), self.generation).ok()?;
                fresh.make(None, &tables.ok()?.tables).ok()?;
                let shown = fresh.snapshot();
                target.revision = shown.header.revision;
                return accepts(&shown, &target).then_some(id);
            }
        }
        Some(id)
    }

    pub(super) fn dispatch(&mut self, event: &mut Event, writes: &mut Vec<Write>) -> Verdict {
        let Some(session) = &mut self.session else {
            return if matches!(event, Event::Observed { .. }) {
                Verdict::Dropped
            } else {
                Verdict::Ended
            };
        };
        match event {
            Event::Clock { by_ms } => {
                if by_ms.is_none() && self.clock.is_some() {
                    return Verdict::AppRefused;
                }
                let delta = by_ms.unwrap_or(0.);
                let before = session.now();
                if !delta.is_finite() || delta < 0. || session.advance(delta).is_err() {
                    return Verdict::AppRefused;
                }
                // The record names the advance the clock settled, after rounding.
                *by_ms = Some(session.now() - before);
                match session.fire_due_timers() {
                    Ok(changed) => {
                        for slot in changed {
                            writes.push(journal::write(
                                &self.plan,
                                slot,
                                session.slot(slot).unwrap(),
                            ));
                            if Some(slot) == self.plan.router {
                                routing::reproject::<DATA, ROUTES, SELECT>(
                                    &self.plan,
                                    session,
                                    &mut self.url,
                                    &mut self.entries,
                                );
                                self.publication.changed(true);
                            }
                        }
                        if !writes.is_empty() {
                            self.publication.changed(false);
                        }
                        Verdict::Accepted
                    }
                    Err(error) => {
                        self.refused.push((
                            self.forgotten + self.turns.len() as u64,
                            refusal::Reason::Action(ActionRefusal {
                                action: None,
                                retry: false,
                                error,
                            }),
                        ));
                        Verdict::CommitRefused
                    }
                }
            }
            Event::Press { node } | Event::Text { node, .. } => {
                use exact_plan::EventKind::{Input, Press};
                let Some(id) = self.numbers.resolve(&session.reader(), *node) else {
                    return Verdict::CommitRefused;
                };
                let (kind, payload) = if let Event::Text { text, .. } = event {
                    let kind = Input;
                    #[cfg(exact_native)]
                    let kind = if self.sites.field_policy
                        && session.handler(id, Input).is_none()
                        && session.handler(id, exact_plan::EventKind::Change).is_some()
                    {
                        exact_plan::EventKind::Change
                    } else {
                        kind
                    };
                    (kind, Some(Value::str(text)))
                } else {
                    (Press, None)
                };
                self.deliver_action(id, kind, payload, writes)
            }
            Event::Back if self.plan.router.is_none() => Verdict::Accepted,
            Event::Back => self.back(writes),
            Event::Scroll {
                node,
                motion,
                position,
            } => {
                let result = self.scroll(*node, *motion, writes);
                *position = result.ok();
                result.map_or_else(|v| v, |_| Verdict::Accepted)
            }
            Event::Shown { .. } => Verdict::Dropped,
            Event::Observed { record, .. } if record.session != self.scene.session() => {
                Verdict::WrongSession
            }
            Event::Observed { record, .. } if record.generation != self.generation => {
                Verdict::StaleGeneration
            }
            Event::Observed { record, value } => self.observed(*record, value, writes),
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::Navigate,
                value,
                ..
            } => {
                let Some(id) = self.navigable(*target) else {
                    return Verdict::Dropped;
                };
                let session = self.session.as_ref().expect("displayed document");
                let reader = session.reader();
                let kind = exact_plan::EventKind::Navigate;
                if let Some(id) = reader.ancestor(id, |i| session.handler(i, kind).is_some()) {
                    let payload = Some(Value::str(value));
                    return self.deliver_action(id, kind, payload, writes);
                }
                self.go(value, writes)
            }
            #[cfg(all(exact_native, exact_canvas_field_events))]
            Event::Native {
                target,
                kind: kind @ (exact_scene::NativeEvent::Focus | exact_scene::NativeEvent::Blur),
                ..
            } => {
                let Some(id) = session.shown_target(&self.numbers, target.node, target.generation)
                else {
                    return Verdict::Dropped;
                };
                if !self
                    .sites
                    .site(session.core(), id)
                    .is_some_and(|(_, site)| {
                        site.node_type == exact_scene_schema::NodeType::TextInput as u8
                    })
                {
                    return Verdict::Dropped;
                }
                let kind = if *kind == exact_scene::NativeEvent::Focus {
                    exact_plan::EventKind::Focus
                } else {
                    exact_plan::EventKind::Blur
                };
                if session.handler(id, kind).is_none() {
                    return Verdict::Accepted;
                }
                self.deliver_action(id, kind, None, writes)
            }
            #[cfg(exact_native)]
            Event::Native { .. } => Verdict::Dropped,
            #[cfg(exact_native)]
            Event::Submit { .. } => Verdict::AppRefused,
        }
    }

    pub(super) fn deliver_action(
        &mut self,
        id: exact_core::SlotId,
        kind: exact_plan::EventKind,
        payload: Option<Value>,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        let session = self.session.as_mut().expect("mounted target");
        let sample = self.clock.as_mut().map(|clock| clock());
        let changed = match session.dispatch_at(id, kind, payload, sample) {
            Ok(changed) => changed,
            Err(error) => {
                self.refused.push((
                    self.forgotten + self.turns.len() as u64,
                    refusal::Reason::Action(ActionRefusal {
                        action: session.handler(id, kind),
                        retry: false,
                        error,
                    }),
                ));
                return Verdict::CommitRefused;
            }
        };
        for slot in changed {
            writes.push(journal::write(
                &self.plan,
                slot,
                session.slot(slot).unwrap(),
            ));
            if Some(slot) == self.plan.router {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    &mut self.url,
                    &mut self.entries,
                );
                self.publication.changed(true);
            }
        }
        self.publication.changed(false);
        Verdict::Accepted
    }

    /// Read the retained host offset after a refused scroll without sending another input.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn probe_window_position(&self, node: u32) -> Option<ScrollPosition> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        let (_, maximum) = session.window_position(id)?;
        Some(ScrollPosition {
            offset: self.numbers.scroll_offset(id),
            maximum,
        })
    }

    fn scroll(
        &mut self,
        node: u32,
        motion: ScrollMotion,
        writes: &mut Vec<Write>,
    ) -> Result<ScrollPosition, Verdict> {
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let reader = session.reader();
        let id = self
            .numbers
            .resolve(&reader, node)
            .ok_or(Verdict::AppRefused)?;
        if !matches!(self.sites.site(session.core(), id), Some((Kind::Scroll, _))) {
            return Err(Verdict::AppRefused);
        }
        if self.covers(node) {
            return Err(Verdict::Dropped);
        }
        #[cfg(test)]
        if self.seed == Seed::ChildWalk {
            let _ = self.texts(node);
        }
        let apply = |old, max| match motion {
            ScrollMotion::Start => 0.,
            ScrollMotion::End => max,
            ScrollMotion::By(by) => old + by,
            ScrollMotion::Offset(at) => at,
        };
        if SELECT & exact_core_plan::LISTS != 0 {
            if let Some((_, maximum)) = session.window_position(id) {
                let at: f64 = apply(self.numbers.scroll_offset(id), maximum);
                if !at.is_finite() {
                    return Err(Verdict::AppRefused);
                }
                return self.scroll_window(id, motion, at.clamp(0., maximum), writes);
            }
        }
        let (offset, maximum) = self
            .numbers
            .scroll(session.core(), id, apply)
            .ok_or(Verdict::AppRefused)?;
        let (has_scroll, has_reachend, frame) = {
            let session = self.session.as_ref().unwrap();
            let frame = session
                .reader()
                .node_at(id.slot)
                .map_or([0.; 4], |r| session.core().host_frame(&r));
            (
                session.handler(id, exact_plan::EventKind::Scroll).is_some(),
                session
                    .handler(id, exact_plan::EventKind::Reachend)
                    .is_some(),
                frame,
            )
        };
        if has_scroll {
            let client_w = f64::from(frame[2]);
            let client_h = f64::from(frame[3]);
            let record = Value::record(vec![
                Value::Number(0.0),
                Value::Number(offset),
                Value::Number(client_w),
                Value::Number(client_h + maximum),
                Value::Number(client_w),
                Value::Number(client_h),
                Value::NONE,
                Value::Number(0.0),
            ]);
            let payload = Value::list(vec![Value::Number(0.0), Value::Number(offset), record]);
            let verdict =
                self.deliver_action(id, exact_plan::EventKind::Scroll, Some(payload), writes);
            if verdict != Verdict::Accepted {
                return Err(verdict);
            }
        }
        if has_reachend && offset >= maximum {
            let verdict = self.deliver_action(id, exact_plan::EventKind::Reachend, None, writes);
            if verdict != Verdict::Accepted {
                return Err(verdict);
            }
        }
        Ok(ScrollPosition { offset, maximum })
    }

    #[inline(never)]
    fn scroll_window(
        &mut self,
        id: exact_core::SlotId,
        motion: ScrollMotion,
        mut offset: f64,
        writes: &mut Vec<Write>,
    ) -> Result<ScrollPosition, Verdict> {
        let first_write = writes.len();
        let mut initial = None;
        for _ in 0..10_000 {
            let frame = self
                .session
                .as_mut()
                .unwrap()
                .report_window(id, offset)
                .map_err(|fault| {
                    let diagnostic = match fault {
                        exact_core::CoreFault::IntegerOverflow => "list.extent-range",
                        exact_core::CoreFault::LayoutRefused(k) => k.key(),
                        _ => "list.window-layout",
                    };
                    self.refused
                        .push((self.recorded(), refusal::Reason::Named(diagnostic)));
                    Verdict::CommitRefused
                })?;
            self.publication.changed(false);
            self.numbers.remember_offset(id, frame.offset);
            if frame.reached {
                let kind = exact_plan::EventKind::Reachend;
                let repeated = initial.is_some();
                let before = initial.get_or_insert_with(|| {
                    let session = self.session.as_ref().unwrap();
                    let action = session.handler(id, kind).expect("edge receiver");
                    self.plan
                        .action(action)
                        .writes
                        .iter()
                        .filter_map(|row| {
                            let slot = self.plan.write(row).slot;
                            Some((slot, session.slot(slot)?.clone()))
                        })
                        .collect::<alloc::collections::BTreeMap<_, _>>()
                });
                let verdict = self.deliver_action(id, kind, None, writes);
                if repeated {
                    // Several geometry reports are one host turn. Its journal
                    // compares the pre-scroll slots with their settled values.
                    writes.truncate(first_write);
                    let session = self.session.as_ref().unwrap();
                    for (&slot, old) in before.iter() {
                        let current = session.slot(slot).expect("live root slot");
                        if old != current {
                            let after = journal::write(&self.plan, slot, current);
                            if after.value != journal::write(&self.plan, slot, old).value {
                                writes.push(after);
                            }
                        }
                    }
                }
                if verdict != Verdict::Accepted {
                    self.session.as_mut().unwrap().rearm_window_end(id);
                    return Err(verdict);
                }
            }
            let (corrected, maximum) = self
                .session
                .as_ref()
                .unwrap()
                .window_position(id)
                .ok_or(Verdict::AppRefused)?;
            let next = if matches!(motion, ScrollMotion::End) {
                maximum
            } else {
                corrected.clamp(0., maximum)
            };
            // An accepted handler can invalidate measurements without moving the anchor.
            if !frame.reached && frame.measured && next == frame.offset && maximum == frame.maximum
            {
                return Ok(ScrollPosition {
                    offset: next,
                    maximum,
                });
            }
            offset = next;
        }
        self.refused.push((
            self.recorded(),
            refusal::Reason::Named("list.window-settlement"),
        ));
        Err(Verdict::AppRefused)
    }

    fn observed(&mut self, record: Observation, value: &[u8], writes: &mut Vec<Write>) -> Verdict {
        use exact_scene::{Observed, Phase};
        let shown = {
            let scene = self.scene.snapshot();
            record.revision == scene.header.revision
                && scene
                    .item(record.node)
                    .is_some_and(|item| item.node.generation == record.node_generation)
        };
        if !shown || self.publication.recovering() {
            return Verdict::Dropped;
        }
        let Ok(text) = exact_engine_host::observation_text(record, value) else {
            return Verdict::Dropped;
        };
        match (Observed::of(record.kind), Phase::of(record.phase)) {
            #[cfg(exact_native)]
            (Some(Observed::Composition | Observed::Value), Some(phase))
                if self.receiver.captured || self.sites.field_policy =>
            {
                self.field_observation(record, phase, text, writes)
            }
            (Some(Observed::Composition), Some(Phase::Completed))
            | (Some(Observed::Value), Some(Phase::Began | Phase::Changed | Phase::Completed)) => {
                let Some(id) = self
                    .session
                    .as_ref()
                    .and_then(|s| self.numbers.resolve(&s.reader(), record.node))
                else {
                    return Verdict::Dropped;
                };
                self.deliver_action(
                    id,
                    exact_plan::EventKind::Input,
                    Some(Value::str(text)),
                    writes,
                )
            }
            (Some(Observed::Composition), Some(_))
            | (Some(Observed::Value), Some(Phase::Cancelled)) => Verdict::Accepted,
            (Some(Observed::Focus), Some(_))
            | (Some(Observed::Navigation | Observed::Scroll), Some(Phase::Cancelled)) => {
                Verdict::Accepted
            }
            // A completed back navigation the platform performed.
            (Some(Observed::Navigation), Some(Phase::Completed)) if self.plan.router.is_some() => {
                self.back(writes)
            }
            (Some(Observed::Navigation), Some(_)) => Verdict::Accepted,
            (Some(Observed::Scroll), Some(_)) => {
                let offset = text.parse::<f64>().ok().filter(|n| n.is_finite());
                let Some(offset) = offset else {
                    return Verdict::Dropped;
                };
                match self.scroll(record.node, ScrollMotion::Offset(offset), writes) {
                    Ok(_) => Verdict::Accepted,
                    Err(Verdict::CommitRefused) => Verdict::CommitRefused,
                    Err(_) => Verdict::Dropped,
                }
            }
            _ => Verdict::Dropped,
        }
    }
}

fn secure(control: Option<&str>) -> bool {
    control.is_some_and(|c| c.eq_ignore_ascii_case("password"))
}
