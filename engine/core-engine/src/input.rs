use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::Value;

/// What a secure field's typed value is recorded as.
const MASKED: &str = "•••";

/// Check key payload length when the native key receiver is installed.
#[cfg(exact_native)]
fn check_key_bytes(kind: exact_scene::NativeEvent, len: usize) -> Result<(), &'static str> {
    if kind == exact_scene::NativeEvent::Key && len > MAX_NATIVE_KEY_BYTES {
        return Err("key input exceeds 256 UTF-8 bytes; send one keyboard record");
    }
    Ok(())
}

/// Parse the wire keyboard record (`chord[\ncode\nrepeat[\nisComposing]]`).
#[cfg(exact_native)]
fn parse_keyboard_event(payload: &str) -> Option<(String, Value)> {
    let mut lines = payload.split('\n');
    let chord = lines.next()?;
    let (mut shift, mut ctrl, mut alt, mut meta) = (false, false, false, false);
    let mut rest = chord;
    while let Some((name, key)) = rest.split_once('+').filter(|(_, key)| !key.is_empty()) {
        match name {
            "Shift" => shift = true,
            "Control" => ctrl = true,
            "Alt" => alt = true,
            "Meta" => meta = true,
            _ => break,
        }
        rest = key;
    }
    if rest.is_empty() {
        return None;
    }
    let key = rest.to_owned();
    let (mut code, mut repeat, mut is_composing) = (String::new(), false, false);
    if let Some(c) = lines.next() {
        if !c.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        code = c.to_owned();
        let flag = |line: Option<&str>| match line? {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        repeat = flag(lines.next())?;
        if let Some(comp) = lines.next() {
            is_composing = flag(Some(comp))?;
        }
        if lines.next().is_some() {
            return None;
        }
    }
    let record = Value::record(vec![
        Value::str(&key),
        Value::Bool(shift),
        Value::Bool(ctrl),
        Value::Bool(alt),
        Value::Bool(meta),
        Value::str(&code),
        Value::Bool(repeat),
        Value::Bool(is_composing),
    ]);
    Some((key, record))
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

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn refused_at_posting(&self, event: &Event) -> Option<Verdict> {
        match event {
            Event::Shown { input, .. } => self.refused_at_posting(input),
            #[cfg(exact_native)]
            Event::Native {
                kind: exact_scene::NativeEvent::Key,
                value,
                ..
            } => {
                if !self.key_receiver_installed {
                    Some(Verdict::WrongSession)
                } else if value.len() > MAX_NATIVE_KEY_BYTES {
                    Some(Verdict::AppRefused)
                } else {
                    None
                }
            }
            #[cfg(exact_native)]
            Event::Native {
                kind: exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave,
                ..
            } if !self.sites.hover => Some(Verdict::WrongSession),
            #[cfg(exact_native)]
            Event::Native {
                kind: exact_scene::NativeEvent::ReorderDrop,
                value,
                ..
            } if exact_scene::parse_reorder_drop_payload(value).is_none() => {
                Some(Verdict::AppRefused)
            }
            #[cfg(exact_native)]
            Event::Submit { .. } => Some(Verdict::AppRefused),
            _ => None,
        }
    }

    pub(super) fn is_secure_slot(
        &self,
        session: &Session<DATA, SELECT>,
        id: exact_core::SlotId,
        site: exact_core_plan::Site,
    ) -> bool {
        if let Some(dynamic) = session.reader().get(id).and_then(|row| {
            row.properties.carried().and_then(|set| {
                match set.get(exact_core_plan::vocab::PropId::Type as u16) {
                    Some(exact_core::scene_delta::columns::Value::Str(text)) => {
                        text.try_string().ok()
                    }
                    _ => None,
                }
            })
        }) {
            return secure(Some(&dynamic));
        }
        secure(self.sites.control(site))
    }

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
        id.and_then(|id| self.sites.site(session.core(), id).map(|(_, s)| (id, s)))
            .is_some_and(|(id, site)| self.is_secure_slot(session, id, site))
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
                    mask: self.is_secure_slot(session, id, site).then_some(MASKED),
                }),
                Some((Kind::Progress, _)) => Some(TextQuery::Field { mask: None }),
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
                Verdict::Accepted
            }
            Event::Press { node } | Event::Text { node, .. } => {
                use exact_plan::EventKind::{Input, Press};
                let Some(id) = self.numbers.resolve(&session.reader(), *node) else {
                    return Verdict::CommitRefused;
                };
                if SELECT & exact_core_plan::CARRIED != 0 {
                    let reader = session.reader();
                    let inert = exact_core_plan::vocab::PropId::Inert as u16;
                    if reader
                        .ancestor(id, |a| {
                            reader
                                .get(a)
                                .is_some_and(|r| r.properties.flag(inert) == Some(true))
                        })
                        .is_some()
                    {
                        return Verdict::Dropped;
                    }
                }
                let (kind, payload) = if let Event::Text { text, .. } = event {
                    let kind = Input;
                    #[cfg(exact_native)]
                    let kind = if self.sites.field_policy
                        && self.session.as_ref().is_some_and(|s| {
                            s.handler(id, Input).is_none()
                                && s.handler(id, exact_plan::EventKind::Change).is_some()
                        }) {
                        exact_plan::EventKind::Change
                    } else {
                        kind
                    };
                    (kind, Some(Value::str(text)))
                } else {
                    if session.handler(id, Press).is_none() {
                        let href_and_target = session.reader().get(id).and_then(|row| {
                            let target = carried::target_prop(&row.properties)?;
                            let href = row
                                .properties
                                .owned(exact_core::scene_delta::StringProperty::Href)
                                .ok()
                                .flatten()?;
                            Some((href, target))
                        });
                        if let Some((href, link_target)) = href_and_target {
                            if let Some(verdict) = self.open_link_target(&href, &link_target) {
                                return verdict;
                            }
                        }
                    }
                    (Press, None)
                };
                self.deliver_action(id, kind, payload, writes)
            }
            Event::Back if self.plan.router.is_none() => Verdict::Accepted,
            #[cfg(all(exact_native, not(exact_core_no_std)))]
            Event::Back if self.dialogs.selected && self.dialogs.back => {
                self.dispatch_dialog_back(writes)
            }
            Event::Back => self.back(writes),
            Event::DismissModal { .. } if self.plan.router.is_none() => Verdict::Accepted,
            Event::DismissModal { modal_root_visit } => {
                self.dismiss_modal_writes(*modal_root_visit, writes)
            }
            Event::Scroll {
                node,
                motion,
                position,
            } => {
                let result = self.scroll(*node, *motion, writes);
                *position = result.ok().flatten();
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
                request,
                value,
                ..
            } => {
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let session = self.session.as_ref().expect("displayed document");
                let reader = session.reader();
                let link_target = reader
                    .get(id)
                    .and_then(|row| carried::target_prop(&row.properties));
                let kind = exact_plan::EventKind::Navigate;
                let verdict =
                    if let Some(id) = reader.ancestor(id, |i| session.handler(i, kind).is_some()) {
                        let payload = Some(Value::str(value));
                        self.deliver_action(id, kind, payload, writes)
                    } else if let Some(verdict) = link_target
                        .as_deref()
                        .and_then(|t| self.open_link_target(value, t))
                    {
                        verdict
                    } else {
                        self.go(value, writes)
                    };
                if verdict == Verdict::Accepted {
                    self.native_decision = exact_scene::NativeDecision::new(
                        *request,
                        target.node,
                        target.generation,
                        0,
                    );
                }
                verdict
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::Activate
                    | exact_scene::NativeEvent::Close
                    | exact_scene::NativeEvent::RequestClose),
                request,
                ..
            } => self.dispatch_native_dialog(*target, *kind, *request, writes),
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
                        site.node_type == exact_core_plan::vocab::NodeType::TextInput as u8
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
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::SwipeRight
                    | exact_scene::NativeEvent::SwipeLeft
                    | exact_scene::NativeEvent::DetentRelease
                    | exact_scene::NativeEvent::HeightRelease
                    | exact_scene::NativeEvent::TransformRelease
                    | exact_scene::NativeEvent::DoubleTap
                    | exact_scene::NativeEvent::LongPress
                    | exact_scene::NativeEvent::PanRelease),
                value,
                ..
            } => {
                let Some((event_kind, args)) = parse_core_gesture_commit(*kind, value) else {
                    return Verdict::AppRefused;
                };
                let Some(id) = session.shown_target(&self.numbers, target.node, target.generation)
                else {
                    return Verdict::Dropped;
                };
                if session.handler(id, event_kind).is_none() {
                    return Verdict::Dropped;
                }
                self.deliver_action_args(id, event_kind, &args, writes)
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::Key,
                value,
                ..
            } => {
                if !self.key_receiver_installed {
                    return Verdict::AppRefused;
                }
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let is_field = self.session.as_ref().is_some_and(|s| {
                    self.sites.site(s.core(), id).is_some_and(|(_, site)| {
                        site.node_type == exact_core_plan::vocab::NodeType::TextInput as u8
                    })
                });
                let handler = self
                    .session
                    .as_ref()
                    .and_then(|s| s.handler(id, exact_plan::EventKind::Key));
                let Some(handler_id) = handler.filter(|_| is_field) else {
                    return Verdict::Dropped;
                };
                let Some((key, record)) = parse_keyboard_event(value) else {
                    return Verdict::AppRefused;
                };
                value.clear();
                let wants_record = self
                    .plan
                    .action(handler_id)
                    .params
                    .iter()
                    .next()
                    .is_some_and(|p| {
                        self.plan.type_(self.plan.param(p).ty).kind == exact_plan::TypeKind::Record
                    });
                let payload = if wants_record {
                    record
                } else {
                    Value::str(&key)
                };
                self.deliver_action(id, exact_plan::EventKind::Key, Some(payload), writes)
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave),
                ..
            } => {
                if !self.sites.hover {
                    return Verdict::AppRefused;
                }
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                if self
                    .session
                    .as_ref()
                    .and_then(|s| s.handler(id, exact_plan::EventKind::Hover))
                    .is_none()
                {
                    return Verdict::Dropped;
                }
                let entered = *kind == exact_scene::NativeEvent::HoverEnter;
                self.deliver_action(
                    id,
                    exact_plan::EventKind::Hover,
                    Some(Value::Bool(entered)),
                    writes,
                )
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::ReorderDrop,
                value,
                ..
            } => self.dispatch_native_reorder_drop(*target, value, writes),
            #[cfg(exact_native)]
            #[allow(unreachable_patterns)]
            Event::Native { .. } => Verdict::Dropped,
            #[cfg(exact_native)]
            Event::Submit { .. } => Verdict::AppRefused,
        }
    }

    pub(super) fn sample_turn_clock(&mut self) -> Option<f64> {
        #[cfg(not(exact_core_no_std))]
        if let Some(sample) = self.clock_arm.turn_sample {
            return Some(sample);
        }
        self.clock.as_mut().map(|clock| clock())
    }

    #[cfg(exact_native)]
    fn deliver_action_args(
        &mut self,
        id: exact_core::SlotId,
        kind: exact_plan::EventKind,
        extra_args: &[Value],
        writes: &mut Vec<Write>,
    ) -> Verdict {
        let sample = self.sample_turn_clock();
        let session = self.session.as_mut().expect("mounted target");
        let changed = match session.dispatch_at_args(id, kind, extra_args, sample) {
            Ok(changed) => changed,
            Err(error) => {
                self.refused.push((
                    self.forgotten + self.turns.len() as u64,
                    refusal::Reason::Action(ActionRefusal::new(
                        session.handler(id, kind),
                        error,
                        false,
                    )),
                ));
                return Verdict::CommitRefused;
            }
        };
        let mut did_route_change = false;
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let start_write = writes.len();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let mut write_pcs = Vec::with_capacity(changed.len());
        for slot in changed {
            #[cfg(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            ))]
            write_pcs.push(session.last_write_pc(slot));
            writes.push(journal::write(
                &self.plan,
                slot,
                session.slot(slot).unwrap(),
            ));
            if Some(slot) == self.plan.router {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    self.viewport,
                    self.dual_screen,
                    self.hinge,
                    &mut self.url,
                    &mut self.entries,
                    &self.covered,
                );
                self.publication.changed(true);
                did_route_change = true;
            }
        }
        let (did_reset, opened_windows) =
            Self::collect_window_commit(session, self.webpage_origin.as_deref());
        let surface_messages = Self::collect_surface_messages(session);
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            for args in session.drain_named_commands("scrollIntoView") {
                if args.len() == 7 {
                    if let Some(list_id) = args[0].as_str() {
                        let _ = session.seek_window_by_id(list_id, &args[1]);
                    }
                }
            }
        }
        self.publication.changed(false);
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.collect_dialog_commands();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.attach_write_sources(&mut writes[start_write..], &write_pcs);
        self.apply_window_commit(did_route_change, did_reset, opened_windows);
        self.surface_messages.extend(surface_messages);
        Verdict::Accepted
    }

    #[cfg(exact_native)]
    fn dispatch_native_dialog(
        &mut self,
        target: Target,
        kind: exact_scene::NativeEvent,
        request: u64,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        let Some(id) = self.live_native_slot(target, kind == exact_scene::NativeEvent::Activate)
        else {
            return Verdict::Dropped;
        };
        let (verdict, allowed) = match kind {
            exact_scene::NativeEvent::Activate => {
                let event = exact_plan::EventKind::Press;
                let has = self
                    .session
                    .as_ref()
                    .expect("displayed document")
                    .handler(id, event)
                    .is_some();
                let verdict = if has {
                    self.deliver_action(id, event, None, writes)
                } else {
                    Verdict::Accepted
                };
                (verdict, false)
            }
            exact_scene::NativeEvent::Close => {
                let event = exact_plan::EventKind::Close;
                let has = self
                    .session
                    .as_ref()
                    .expect("displayed document")
                    .handler(id, event)
                    .is_some();
                let verdict = if has {
                    self.deliver_action(id, event, None, writes)
                } else {
                    Verdict::Accepted
                };
                (verdict, false)
            }
            exact_scene::NativeEvent::RequestClose => {
                let session = self.session.as_mut().expect("displayed document");
                if !session.drain_commands().is_empty() {
                    self.refused.push((
                        self.recorded(),
                        refusal::Reason::Named("native.unhandled-commands"),
                    ));
                    return Verdict::CommitRefused;
                }
                let event = exact_plan::EventKind::Cancel;
                let has = session.handler(id, event).is_some();
                let verdict = if has {
                    self.deliver_action(id, event, None, writes)
                } else {
                    Verdict::Accepted
                };
                let commands = self
                    .session
                    .as_mut()
                    .expect("displayed document")
                    .drain_commands();
                (verdict, commands.is_empty())
            }
            _ => return Verdict::Dropped,
        };
        if verdict == Verdict::Accepted {
            self.native_decision = exact_scene::NativeDecision::new(
                request,
                target.node,
                target.generation,
                u32::from(allowed),
            );
        }
        verdict
    }

    pub(super) fn deliver_action(
        &mut self,
        id: exact_core::SlotId,
        kind: exact_plan::EventKind,
        payload: Option<Value>,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        #[cfg(not(exact_core_no_std))]
        self.sync_geometry_frames();
        let sample = self.sample_turn_clock();
        let session = self.session.as_mut().expect("mounted target");
        let changed = match session.dispatch_at(id, kind, payload, sample) {
            Ok(changed) => changed,
            Err(error) => {
                self.refused.push((
                    self.forgotten + self.turns.len() as u64,
                    refusal::Reason::Action(ActionRefusal::new(
                        session.handler(id, kind),
                        error,
                        false,
                    )),
                ));
                return Verdict::CommitRefused;
            }
        };
        let mut did_route_change = false;
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let start_write = writes.len();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let mut write_pcs = Vec::with_capacity(changed.len());
        for slot in changed {
            #[cfg(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            ))]
            write_pcs.push(session.last_write_pc(slot));
            writes.push(journal::write(
                &self.plan,
                slot,
                session.slot(slot).unwrap(),
            ));
            if Some(slot) == self.plan.router {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    self.viewport,
                    self.dual_screen,
                    self.hinge,
                    &mut self.url,
                    &mut self.entries,
                    &self.covered,
                );
                self.publication.changed(true);
                did_route_change = true;
            }
        }
        let (did_reset, opened_windows) =
            Self::collect_window_commit(session, self.webpage_origin.as_deref());
        let surface_messages = Self::collect_surface_messages(session);
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            for args in session.drain_named_commands("scrollIntoView") {
                if args.len() == 7 {
                    if let Some(list_id) = args[0].as_str() {
                        let _ = session.seek_window_by_id(list_id, &args[1]);
                    }
                }
            }
        }
        self.publication.changed(false);
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.collect_dialog_commands();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.attach_write_sources(&mut writes[start_write..], &write_pcs);
        self.apply_window_commit(did_route_change, did_reset, opened_windows);
        self.surface_messages.extend(surface_messages);
        Verdict::Accepted
    }

    /// Handle a link carrying `PropId::Target` (`_blank` or `_exact_*`) by emitting
    /// a typed `WindowIntent::Open` directly from `CoreEngine` (`LLP 1212.002` D3).
    fn open_link_target(&mut self, url: &str, link_target: &str) -> Option<Verdict> {
        if !link_target.eq_ignore_ascii_case("_blank") && !link_target.starts_with("_exact_") {
            return None;
        }
        let session = self.session.as_ref()?;
        let reuse_override = match link_target {
            "_exact_reuse" => Some(true),
            "_exact_auto" => None,
            _ => Some(false),
        };
        let resolved = if link_target.starts_with("_exact_") {
            session.route().and_then(|(routes, _)| {
                routes
                    .entity_key(url, reuse_override, self.webpage_origin.as_deref())
                    .ok()
                    .map(|key| {
                        let reuse = reuse_override.unwrap_or_else(|| key.is_some());
                        (key, reuse)
                    })
            })
        } else {
            Some((None, false))
        };
        if let Some((target_id, reuse)) = resolved {
            #[cfg(not(exact_core_no_std))]
            let issued_epoch = self.seen_auth_epoch;
            #[cfg(exact_core_no_std)]
            let issued_epoch = 0u64;
            self.window_intents.push(WindowIntent::Open {
                url: url.to_owned(),
                target_id,
                reuse,
                issued_epoch,
            });
            Some(Verdict::Accepted)
        } else {
            Some(Verdict::AppRefused)
        }
    }

    pub(super) fn collect_window_commit(
        session: &mut exact_core_plan::Session<DATA, SELECT>,
        webpage_origin: Option<&str>,
    ) -> (bool, Vec<(String, Option<String>, bool)>) {
        let did_reset = session.take_did_reset();
        let commands = session.drain_named_commands("openWindow");
        let mut opened_windows = Vec::new();
        for args in commands {
            if let Some(url) = args.first().and_then(Value::as_str) {
                let reuse_override = match args.get(1) {
                    Some(Value::Bool(b)) => Some(*b),
                    _ => None,
                };
                let (target_id, reuse) = session
                    .route()
                    .map(|(routes, _)| {
                        let key = routes
                            .entity_key(url, reuse_override, webpage_origin)
                            .ok()
                            .flatten();
                        let reuse = reuse_override.unwrap_or_else(|| key.is_some());
                        (key, reuse)
                    })
                    .unwrap_or((None, reuse_override.unwrap_or(false)));
                opened_windows.push((url.to_owned(), target_id, reuse));
            }
        }
        (did_reset, opened_windows)
    }

    pub(super) fn collect_surface_messages(
        session: &mut exact_core_plan::Session<DATA, SELECT>,
    ) -> Vec<crate::SurfaceMessage> {
        let mut out = Vec::new();
        for args in session.drain_named_commands("postMessage") {
            if let (Some(text), Some(target)) = (
                args.first().and_then(Value::as_str),
                args.get(1).and_then(Value::as_str),
            ) {
                out.push(crate::SurfaceMessage {
                    target: target.to_owned(),
                    text: text.to_owned(),
                });
            }
        }
        out
    }

    pub(super) fn apply_window_commit(
        &mut self,
        did_route_change: bool,
        did_reset: bool,
        opened_windows: Vec<(String, Option<String>, bool)>,
    ) {
        if did_route_change {
            self.sync_window_target();
        }
        if did_reset && !self.plan.route_guards.is_empty() {
            self.broadcast_auth_fence_if_attached();
        }
        #[cfg(not(exact_core_no_std))]
        let issued_epoch = self.seen_auth_epoch;
        #[cfg(exact_core_no_std)]
        let issued_epoch = 0u64;
        for (url, target_id, reuse) in opened_windows {
            self.window_intents.push(WindowIntent::Open {
                url,
                target_id,
                reuse,
                issued_epoch,
            });
        }
    }

    /// Read the retained host offset after a refused scroll without sending another input.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn probe_window_position(&self, node: u32) -> Option<ScrollPosition> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        let (offset, maximum) = session.observed_window_position(id)?;
        Some(ScrollPosition { offset, maximum })
    }

    /// Safe scroll-offset interval over which active drag/deceleration frames
    /// need not wake the engine.
    pub fn scroll_quiet_interval(&self, node: u32) -> Option<(f64, f64)> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        if !matches!(self.sites.site(session.core(), id), Some((Kind::Scroll, _))) {
            return None;
        }
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            if session.window_position(id).is_some() {
                return session.window_quiet_interval(id);
            }
        }
        Some((f64::NEG_INFINITY, f64::INFINITY))
    }

    /// Mark whether subsequent scroll reports come from active user interaction.
    pub fn set_scroll_interactive(&mut self, _active: bool) {}

    /// Live views renewed in place by row rebinding since the previous read.
    /// The incremental core retires and creates row slots rather than rebinding in place.
    pub fn take_renewed_views(&mut self) -> Vec<u32> {
        Vec::new()
    }

    #[cfg(exact_native)]
    pub fn install_field_policy(&mut self) {
        self.sites.field_policy = true;
    }

    #[cfg(exact_native)]
    pub fn install_field_submit(&mut self) {
        self.sites.submit = true;
    }

    #[cfg(exact_native)]
    pub fn install_key_receiver(&mut self) {
        self.key_receiver_installed = true;
    }

    #[cfg(exact_native)]
    pub fn install_hover_receiver(&mut self) {
        self.sites.hover = true;
    }

    #[cfg(exact_native)]
    pub fn install_gesture_receiver(&mut self) {}

    #[cfg(exact_native)]
    pub fn key_payload_bound(
        &self,
    ) -> Option<fn(exact_scene::NativeEvent, usize) -> Result<(), &'static str>> {
        self.key_receiver_installed.then_some(check_key_bytes)
    }

    #[cfg(exact_native)]
    pub fn native_decision(&self) -> exact_scene::NativeDecision {
        self.native_decision
    }

    #[cfg(exact_native)]
    pub fn live_alert_target(&self, target: Target) -> bool {
        self.scene
            .snapshot()
            .item(target.node)
            .is_some_and(|item| item.node.generation == target.generation)
    }

    /// Update or clear a replaced image node's host-reported natural size in points.
    pub fn set_image_intrinsic(&mut self, node: u32, size: Option<(f32, f32)>) -> Verdict {
        let Some(session) = &mut self.session else {
            return Verdict::Ended;
        };
        let Some(id) = self.numbers.resolve(&session.reader(), node) else {
            return Verdict::Dropped;
        };
        let is_image = self
            .sites
            .site(session.core(), id)
            .is_some_and(|(_, site)| {
                site.node_type == exact_core_plan::vocab::NodeType::Image as u8
            });
        if !is_image {
            return Verdict::AppRefused;
        }
        if let Some((w, h)) = size {
            if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
                return Verdict::AppRefused;
            }
        }
        if session.set_intrinsic_size(id, size).is_err() {
            return Verdict::AppRefused;
        }
        #[cfg(not(exact_core_no_std))]
        {
            match size {
                Some(dim) => {
                    self.image_intrinsics
                        .insert((node, id.generation), Some(dim));
                }
                None => {
                    self.image_intrinsics.remove(&(node, id.generation));
                }
            }
        }
        self.publication.changed(false);
        Verdict::Accepted
    }

    fn scroll(
        &mut self,
        node: u32,
        motion: ScrollMotion,
        writes: &mut Vec<Write>,
    ) -> Result<Option<ScrollPosition>, Verdict> {
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let reader = session.reader();
        let id = self
            .numbers
            .resolve(&reader, node)
            .ok_or(Verdict::AppRefused)?;
        if !matches!(self.sites.site(session.core(), id), Some((Kind::Scroll, _))) {
            return Err(Verdict::AppRefused);
        }
        if self.covers(id, node) {
            return Err(Verdict::Dropped);
        }
        #[cfg(exact_native)]
        if !self.covered_headers.is_empty() {
            let mut leaving = Vec::new();
            let mut cur = Some(id);
            while let Some(slot) = cur {
                if self.covered_headers.contains(&slot) {
                    leaving.push(slot);
                }
                cur = reader
                    .get(slot)
                    .and_then(|n| n.layout)
                    .and_then(|l| l.parent);
            }
            if !leaving.is_empty() {
                for &slot in &leaving {
                    self.covered_headers.remove(&slot);
                }
                if let Some(session) = self.session.as_mut() {
                    let _ = session.set_covered_headers(&leaving, &[]);
                }
            }
        }
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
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
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            let remeasures = session.window_remeasures(id);
            if let Some((offset, maximum)) = session.observed_window_position(id) {
                let mut at: f64 = apply(offset, maximum);
                if !at.is_finite() {
                    return Err(Verdict::AppRefused);
                }
                // A row rendered again since its height was measured may have changed the
                // extent. Where the motion would be clamped against the extent the list
                // holds, the row is measured where the list stands first, and the motion is
                // clamped against the extent that measurement gives. The settlement follows
                // the measured end for `End` on its own.
                let reaches = at > maximum && !matches!(motion, ScrollMotion::End);
                let mut maximum = maximum;
                if remeasures && reaches {
                    self.scroll_window(id, ScrollMotion::Offset(offset), offset, writes)?;
                    let session = self.session.as_ref().ok_or(Verdict::Ended)?;
                    let (offset, measured) = session
                        .observed_window_position(id)
                        .ok_or(Verdict::AppRefused)?;
                    maximum = measured;
                    at = apply(offset, maximum);
                    if !at.is_finite() {
                        return Err(Verdict::AppRefused);
                    }
                }
                return self.scroll_window(id, motion, at.clamp(0., maximum), writes);
            }
        }
        let core = session.core();
        let port = core.scroll_port(id).ok_or(Verdict::AppRefused)?;
        let style = core.computed_style(id);
        let horizontal = style.as_ref().is_some_and(|s| {
            matches!(s.display, exact_core::style_ir::Display::Flex)
                && matches!(s.flex_direction, exact_core::style_ir::FlexDirection::Row)
        });
        let padding_end =
            style
                .as_ref()
                .map_or(0.0, |s| match s.padding[if horizontal { 1 } else { 2 }] {
                    exact_core::style_ir::StyleValue::Length(units) => f64::from(units) / 64.0,
                    _ => 0.0,
                });
        let reader = session.reader();
        let order = reader.child_order(id);
        let mut extent = 0.0f64;
        for i in 0..order.len() {
            if let Some(child) = order.get(i).and_then(|c| core.layout_output(c)) {
                let edge = if horizontal {
                    f64::from(child.rect.x + child.rect.width) / 64.0 - f64::from(port.left)
                } else {
                    f64::from(child.rect.y + child.rect.height) / 64.0 - f64::from(port.top)
                };
                extent = extent.max(edge);
            }
        }
        let client = f64::from(if horizontal { port.width } else { port.height });
        let computed_max = (extent + padding_end - client).max(0.0);
        let maximum = if horizontal {
            computed_max
        } else {
            computed_max.max(port.maximum)
        };
        let next = apply(self.numbers.scroll_offset(id), maximum);
        if !next.is_finite() {
            return Err(Verdict::AppRefused);
        }
        let offset = next.clamp(0.0, maximum);
        self.numbers.remember_offset(id, offset);
        Ok(Some(ScrollPosition { offset, maximum }))
    }

    #[inline(never)]
    fn scroll_window(
        &mut self,
        id: exact_core::SlotId,
        motion: ScrollMotion,
        mut offset: f64,
        writes: &mut Vec<Write>,
    ) -> Result<Option<ScrollPosition>, Verdict> {
        let first_write = writes.len();
        let mut initial = None;
        for _ in 0..10_000 {
            let frame = self
                .session
                .as_mut()
                .unwrap()
                .report_window(id, offset)
                .map_err(|error| {
                    use exact_core::{CoreFault, CoreVerdict, RefusalCause};
                    use exact_core_plan::ActionError;
                    let reason = match error {
                        ActionError::Core(
                            CoreVerdict::Refused(RefusalCause::Fault(f))
                            | CoreVerdict::InvalidPlan(f),
                        ) => refusal::Reason::Named(match f {
                            CoreFault::IntegerOverflow => "list.extent-range",
                            CoreFault::LayoutRefused(k) => k.key(),
                            _ => "list.window-layout",
                        }),
                        ActionError::Core(_) => refusal::Reason::Named("list.window-layout"),
                        _ => refusal::Reason::delivery(None, error).0,
                    };
                    self.refused.push((self.recorded(), reason));
                    Verdict::CommitRefused
                })?;
            self.publication.changed(false);
            let reached_kind = if frame.reached_start {
                Some(exact_plan::EventKind::Reachstart)
            } else if frame.reached {
                Some(exact_plan::EventKind::Reachend)
            } else {
                None
            };
            if let Some(kind) = reached_kind {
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
                    let session = self.session.as_mut().unwrap();
                    if kind == exact_plan::EventKind::Reachstart {
                        session.rearm_window_start(id);
                    } else {
                        session.rearm_window_end(id);
                    }
                    return Err(verdict);
                }
            }
            let Some((corrected, maximum)) = self.session.as_ref().unwrap().window_position(id)
            else {
                return Ok(None);
            };
            let next = if matches!(motion, ScrollMotion::End) {
                maximum
            } else {
                corrected.clamp(0., maximum)
            };
            // An accepted handler can invalidate measurements without moving the anchor.
            if reached_kind.is_none()
                && frame.measured
                && next == frame.offset
                && maximum == frame.maximum
            {
                return Ok(Some(ScrollPosition {
                    offset: next,
                    maximum,
                }));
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
            (Some(Observed::Composition | Observed::Value), Some(phase)) => {
                if !self
                    .scene
                    .snapshot()
                    .item(record.node)
                    .is_some_and(|item| item.node.flags & exact_scene::flag::EDITABLE != 0)
                {
                    return Verdict::Dropped;
                }
                if (Observed::of(record.kind) == Some(Observed::Composition)
                    && matches!(phase, Phase::Began | Phase::Changed))
                    || phase == Phase::Cancelled
                {
                    Verdict::Accepted
                } else {
                    self.dispatch(
                        &mut Event::Text {
                            node: record.node,
                            text: text.into(),
                        },
                        writes,
                    )
                }
            }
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

#[cfg(exact_native)]
fn parse_core_gesture_commit(
    kind: exact_scene::NativeEvent,
    value: &str,
) -> Option<(exact_plan::EventKind, Vec<Value>)> {
    use exact_plan::EventKind;
    use exact_scene::NativeEvent;
    let pixel = |v: f64| v.is_finite() && (v as f32).is_finite();
    let parse_n = |s: &str, expected: usize| -> Option<Vec<f64>> {
        if s.len() > 256 {
            return None;
        }
        let mut out = Vec::with_capacity(expected);
        for part in s.split(',') {
            let v = part.parse::<f64>().ok()?;
            if !v.is_finite() {
                return None;
            }
            out.push(v);
        }
        (out.len() == expected).then_some(out)
    };
    match kind {
        NativeEvent::SwipeRight => value
            .is_empty()
            .then(|| (EventKind::Swiperight, Vec::new())),
        NativeEvent::SwipeLeft => value.is_empty().then(|| (EventKind::Swipeleft, Vec::new())),
        NativeEvent::DoubleTap => value.is_empty().then(|| (EventKind::Dblclick, Vec::new())),
        NativeEvent::LongPress => value.is_empty().then(|| (EventKind::Longpress, Vec::new())),
        NativeEvent::PanRelease => {
            let nums = parse_n(value, 2)?;
            Some((
                EventKind::Panrelease,
                vec![Value::Number(nums[0]), Value::Number(nums[1])],
            ))
        }
        NativeEvent::DetentRelease => {
            let nums = parse_n(value, 2)?;
            pixel(nums[0]).then(|| {
                (
                    EventKind::Detentrelease,
                    vec![Value::Number(nums[0]), Value::Number(nums[1])],
                )
            })
        }
        NativeEvent::HeightRelease => {
            let nums = parse_n(value, 2)?;
            (pixel(nums[0]) && nums[0] >= 0.0 && nums[0] <= f32::MAX as f64).then(|| {
                (
                    EventKind::Heightrelease,
                    vec![Value::Number(nums[0]), Value::Number(nums[1])],
                )
            })
        }
        NativeEvent::TransformRelease => {
            let nums = parse_n(value, 6)?;
            (pixel(nums[0])
                && pixel(nums[1])
                && pixel(nums[2])
                && nums[2] > 0.0
                && (nums[2] as f32) > 0.0)
                .then(|| {
                    (
                        EventKind::Transformrelease,
                        nums.into_iter().map(Value::Number).collect(),
                    )
                })
        }
        _ => None,
    }
}

#[cfg(all(test, exact_native))]
mod gesture_commit_tests {
    use super::*;
    use exact_scene::NativeEvent;

    #[test]
    fn gesture_commit_core_parser_validates_domains_and_bounds() {
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::SwipeRight, ""),
            Some((exact_plan::EventKind::Swiperight, vec![]))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::SwipeLeft, "extra"),
            None
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::DetentRelease, "-220,-12.5"),
            Some((
                exact_plan::EventKind::Detentrelease,
                vec![Value::Number(-220.0), Value::Number(-12.5)]
            ))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::HeightRelease, "-1,0"),
            None
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::TransformRelease, "10,20,1.5,1,2,0.1"),
            Some((
                exact_plan::EventKind::Transformrelease,
                vec![
                    Value::Number(10.0),
                    Value::Number(20.0),
                    Value::Number(1.5),
                    Value::Number(1.0),
                    Value::Number(2.0),
                    Value::Number(0.1),
                ]
            ))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::TransformRelease, "10,20,0,1,2,0.1"),
            None
        );
    }
}
