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

/// Clear a secure field's captured value from the recorded cause and its turn's writes.
#[cfg(exact_native)]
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
                if !self.view.key_receiver_installed {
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
            } if !self.view.sites.hover => Some(Verdict::WrongSession),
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
        let row = session.reader().get(id);
        let textarea = row.as_ref().is_some_and(|row| {
            row.properties
                .string(exact_core::scene_delta::StringProperty::SemanticTag)
                .is_some_and(|tag| tag == "textarea")
        }) || (site.declaration != exact_core_plan::lists::VIEW
            && self
                .plan
                .node(exact_plan::NodesId(site.declaration))
                .bindings
                .iter()
                .any(|b_id| {
                    let b = self.plan.binding(b_id);
                    b.kind == exact_plan::BindingKind::Prop
                        && b.id == exact_core_plan::vocab::PropId::SemanticTag as u16
                        && exact_core_plan::literal_value(&self.plan, &b)
                            .is_some_and(|v| v.as_str() == Some("textarea"))
                }));
        if textarea {
            return false;
        }
        if let Some(dynamic) = row.and_then(|row| {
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
        secure(self.view.sites.control(site))
    }

    /// The event types into a password field.
    #[cfg(exact_native)]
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
                    s.shown_target(&self.view.numbers, record.node, record.node_generation)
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
        let id = self.view.numbers.resolve(&session.reader(), node);
        id.and_then(|id| {
            self.view
                .sites
                .site(session.core(), id)
                .map(|(_, s)| (id, s))
        })
        .is_some_and(|(id, site)| self.is_secure_slot(session, id, site))
    }

    /// Each text and input value in the node's subtree, in displayed order. A text node
    /// without a text binding contributes nothing; a password field's value is masked.
    pub(super) fn texts(&self, node: u32) -> Result<Vec<String>, Verdict> {
        let session = self.session.as_ref().ok_or(Verdict::Ended)?;
        let reader = session.reader();
        let root = self.view.numbers.resolve(&reader, node);
        use exact_core::scene_delta::TextQuery;
        reader
            .shown_texts(root, |id| match self.view.sites.site(session.core(), id) {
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
        let id = s.shown_target(&self.view.numbers, target.node, target.generation)?;
        if self.view.status.recovering() || !accepts(&self.view.scene.snapshot(), &target) {
            return None;
        }
        if self.view.status.dirty() && self.plan.router.is_some() {
            let tables = self.view.sites.project::<EDITS>(
                &s.style_reader(),
                &self.view.entries,
                &mut self.view.numbers.clone(),
            );
            #[cfg(exact_native)]
            {
                let mut producer =
                    Producer::new(self.view.scene.session(), self.view.generation).ok()?;
                producer.walked(tables.ok()?.tables).ok()?;
                target.revision = producer.snapshot().header.revision;
                return accepts(producer.snapshot(), &target).then_some(id);
            }
            #[cfg(not(exact_native))]
            {
                let mut fresh = Scene::new(self.view.scene.session(), self.view.generation).ok()?;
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
                if by_ms.is_none() && self.timing.clock.is_some() {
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
                let Some(id) = self.view.numbers.resolve(&session.reader(), *node) else {
                    return Verdict::CommitRefused;
                };
                {
                    let reader = session.reader();
                    if self.view.slot_inert(&reader, id) || self.view.slot_disabled(&reader, id) {
                        return Verdict::Dropped;
                    }
                }
                let (kind, payload) = if let Event::Text { text, .. } = event {
                    let has_input = session.handler(id, Input).is_some();
                    let has_change = session.handler(id, exact_plan::EventKind::Change).is_some();
                    let kind = if !has_input && has_change {
                        exact_plan::EventKind::Change
                    } else {
                        Input
                    };
                    let value = if crate::carried::control_type_of(
                        &self.plan,
                        &self.view.sites,
                        session,
                        id,
                    )
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("range"))
                    {
                        match text.trim().parse::<f64>() {
                            Ok(n) if n.is_finite() => Value::Number(n),
                            _ => return Verdict::CommitRefused,
                        }
                    } else {
                        Value::str(text)
                    };
                    (kind, Some(value))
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
                        #[cfg(not(exact_core_no_std))]
                        let dialog_cmd = if SELECT & exact_core_plan::CARRIED != 0 {
                            crate::carried::dialog_command_of(session, id)
                        } else {
                            None
                        };
                        if let Some((href, link_target)) = href_and_target {
                            if let Some(verdict) = self.open_link_target(&href, &link_target) {
                                return verdict;
                            }
                        }
                        #[cfg(not(exact_core_no_std))]
                        if let Some((cmd, target_id)) = dialog_cmd {
                            let session = self.session.as_mut().expect("mounted target");
                            return crate::carried::run_dialog_command_button(
                                session, &cmd, &target_id,
                            );
                        }
                    }
                    (Press, None)
                };
                self.deliver_action(id, kind, payload, writes)
            }
            Event::Back if self.plan.router.is_none() => Verdict::Accepted,
            #[cfg(all(exact_native, not(exact_core_no_std)))]
            Event::Back if self.view.dialogs.back || self.view.sites.back_guards => {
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
            Event::Observed { record, .. } if record.session != self.view.scene.session() => {
                Verdict::WrongSession
            }
            Event::Observed { record, .. } if record.generation != self.view.generation => {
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
                    self.view.native_decision = exact_scene::NativeDecision::new(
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
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind: kind @ (exact_scene::NativeEvent::Focus | exact_scene::NativeEvent::Blur),
                ..
            } => {
                let check = *kind == exact_scene::NativeEvent::Focus;
                let Some(id) = self.live_native_slot_or_view_exit(*target, check, !check) else {
                    return Verdict::Dropped;
                };
                let session = self.session.as_ref().expect("displayed document");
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
                kind: exact_scene::NativeEvent::Contextmenu,
                ..
            } => {
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let session = self.session.as_ref().expect("displayed document");
                if session
                    .handler(id, exact_plan::EventKind::Contextmenu)
                    .is_none()
                {
                    return Verdict::Accepted;
                }
                self.deliver_action(id, exact_plan::EventKind::Contextmenu, None, writes)
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::Load
                    | exact_scene::NativeEvent::Message
                    | exact_scene::NativeEvent::Submit),
                value,
                ..
            } => {
                let lifecycle = *kind != exact_scene::NativeEvent::Submit;
                let Some(id) = self.live_native_slot_or_view_exit(*target, true, lifecycle) else {
                    return Verdict::Dropped;
                };
                let event_kind = match *kind {
                    exact_scene::NativeEvent::Load => exact_plan::EventKind::Load,
                    exact_scene::NativeEvent::Message => exact_plan::EventKind::Message,
                    exact_scene::NativeEvent::Submit => exact_plan::EventKind::Submit,
                    _ => unreachable!(),
                };
                let has = self
                    .session
                    .as_ref()
                    .expect("displayed document")
                    .handler(id, event_kind)
                    .is_some();
                if !has {
                    return Verdict::Accepted;
                }
                let payload = if event_kind == exact_plan::EventKind::Message {
                    Some(Value::str(value))
                } else {
                    None
                };
                self.deliver_action(id, event_kind, payload, writes)
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::ControlInput
                    | exact_scene::NativeEvent::ControlChange),
                value,
                ..
            } => {
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let event_kind = if *kind == exact_scene::NativeEvent::ControlInput {
                    exact_plan::EventKind::Input
                } else {
                    exact_plan::EventKind::Change
                };
                let (has_handler, payload, raw_str) = {
                    let session = self.session.as_ref().expect("displayed document");
                    let has = session.handler(id, event_kind).is_some();
                    if !has {
                        (false, Value::Option(None), String::new())
                    } else {
                        let node_kind = self.view.sites.site(session.core(), id).map(|(k, _)| k);
                        let (payload, raw_str) = match node_kind {
                            Some(Kind::Checkbox | Kind::Switch) => {
                                let b = matches!(
                                    value.trim().to_ascii_lowercase().as_str(),
                                    "true" | "1" | "on"
                                );
                                (
                                    Value::Bool(b),
                                    if b {
                                        "true".to_owned()
                                    } else {
                                        "false".to_owned()
                                    },
                                )
                            }
                            Some(Kind::Range) => {
                                let Ok(parsed) = value.trim().parse::<f64>() else {
                                    return Verdict::CommitRefused;
                                };
                                if !parsed.is_finite() {
                                    return Verdict::CommitRefused;
                                }
                                let sanitized = session
                                    .reader()
                                    .get(id)
                                    .map(|row| {
                                        let (min, max, step) =
                                            crate::carried::range_bounds_from_props(
                                                &row.properties,
                                            );
                                        crate::carried::sanitize_range_value(min, max, step, parsed)
                                    })
                                    .unwrap_or(parsed);
                                (Value::Number(sanitized), format!("{sanitized}"))
                            }
                            _ => (Value::str(value), value.clone()),
                        };
                        (true, payload, raw_str)
                    }
                };
                if !has_handler {
                    return Verdict::Accepted;
                }
                let input_record = Value::record(vec![
                    Value::str(&raw_str),
                    Value::str(""),
                    Value::Bool(false),
                ]);
                self.deliver_control_event(id, event_kind, payload, input_record, writes)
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
                let Some((event_kind, args)) =
                    gesture_commit::parse_core_gesture_commit(*kind, value)
                else {
                    return Verdict::AppRefused;
                };
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let session = self.session.as_ref().expect("displayed document");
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
                if !self.view.key_receiver_installed {
                    return Verdict::AppRefused;
                }
                let Some(id) = self.live_native_slot(*target, true) else {
                    return Verdict::Dropped;
                };
                let handler = self
                    .session
                    .as_ref()
                    .and_then(|s| s.handler(id, exact_plan::EventKind::Key));
                let Some(handler_id) = handler else {
                    return Verdict::Dropped;
                };
                let Some((key, record)) = crate::carried::parse_keyboard_event(value) else {
                    return Verdict::AppRefused;
                };
                value.clear();
                let params = &self.plan.action(handler_id).params;
                let mut param_iter = params.iter();
                let first_record = param_iter.next().is_some_and(|p| {
                    self.plan.type_(self.plan.param(p).ty).kind == exact_plan::TypeKind::Record
                });
                let second_record = param_iter.next().is_some_and(|p| {
                    self.plan.type_(self.plan.param(p).ty).kind == exact_plan::TypeKind::Record
                });
                if !first_record && second_record {
                    let args = [Value::str(&key), record];
                    self.deliver_action_args(id, exact_plan::EventKind::Key, &args, writes)
                } else {
                    let payload = if first_record {
                        record
                    } else {
                        Value::str(&key)
                    };
                    self.deliver_action(id, exact_plan::EventKind::Key, Some(payload), writes)
                }
            }
            #[cfg(exact_native)]
            Event::Native {
                target,
                kind:
                    kind @ (exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave),
                ..
            } => {
                if !self.view.sites.hover {
                    return Verdict::AppRefused;
                }
                let leaving = *kind == exact_scene::NativeEvent::HoverLeave;
                let Some(id) = self.live_native_slot_or_view_exit(*target, true, leaving) else {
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
        if let Some(sample) = self.timing.arm.turn_sample {
            return Some(sample);
        }
        self.timing.clock.as_mut().map(|clock| clock())
    }

    #[cfg(exact_native)]
    fn deliver_control_event(
        &mut self,
        id: exact_core::SlotId,
        kind: exact_plan::EventKind,
        payload: Value,
        input_record: Value,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        #[cfg(not(exact_core_no_std))]
        self.sync_geometry_frames();
        let sample = self.sample_turn_clock();
        let session = self.session.as_mut().expect("mounted target");
        let changed = match session.dispatch_control_event(id, kind, payload, input_record, sample)
        {
            Ok(changed) => changed,
            Err(error) => {
                self.log.refused.push((
                    self.log.forgotten + self.log.turns.len() as u64,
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
                    self.window.split_geometry(),
                    &mut self.url,
                    &mut self.view.entries,
                    &self.view.covered,
                );
                self.view.status.changed(true);
                did_route_change = true;
            }
        }
        let (did_reset, opened_windows) =
            Self::collect_window_commit(session, self.window.webpage_origin.as_deref());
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
        self.view.status.changed(false);
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.collect_dialog_commands();
        #[cfg(not(exact_core_no_std))]
        self.collect_host_commands();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.attach_write_sources(&mut writes[start_write..], &write_pcs);
        self.apply_window_commit(did_route_change, did_reset, opened_windows);
        self.window.surface_messages.extend(surface_messages);
        Verdict::Accepted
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
                self.log.refused.push((
                    self.log.forgotten + self.log.turns.len() as u64,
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
                    self.window.split_geometry(),
                    &mut self.url,
                    &mut self.view.entries,
                    &self.view.covered,
                );
                self.view.status.changed(true);
                did_route_change = true;
            }
        }
        let (did_reset, opened_windows) =
            Self::collect_window_commit(session, self.window.webpage_origin.as_deref());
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
        self.view.status.changed(false);
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.collect_dialog_commands();
        #[cfg(not(exact_core_no_std))]
        self.collect_host_commands();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.attach_write_sources(&mut writes[start_write..], &write_pcs);
        self.apply_window_commit(did_route_change, did_reset, opened_windows);
        self.window.surface_messages.extend(surface_messages);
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
                let prior_commands = self
                    .session
                    .as_mut()
                    .expect("displayed document")
                    .drain_commands();
                #[cfg(not(exact_core_no_std))]
                let dialog_cmds_before = self.pending_dialog_command_count();
                let event = exact_plan::EventKind::Cancel;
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
                let commands = self
                    .session
                    .as_mut()
                    .expect("displayed document")
                    .drain_commands();
                #[cfg(not(exact_core_no_std))]
                let dialog_cmds_added = self.pending_dialog_command_count() > dialog_cmds_before;
                #[cfg(exact_core_no_std)]
                let dialog_cmds_added = false;
                if !prior_commands.is_empty() {
                    self.session
                        .as_mut()
                        .expect("displayed document")
                        .restore_commands(prior_commands);
                }
                (verdict, commands.is_empty() && !dialog_cmds_added)
            }
            _ => return Verdict::Dropped,
        };
        if verdict == Verdict::Accepted {
            self.view.native_decision = exact_scene::NativeDecision::new(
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
                self.log.refused.push((
                    self.log.forgotten + self.log.turns.len() as u64,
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
                    self.window.split_geometry(),
                    &mut self.url,
                    &mut self.view.entries,
                    &self.view.covered,
                );
                self.view.status.changed(true);
                did_route_change = true;
            }
        }
        let (did_reset, opened_windows) =
            Self::collect_window_commit(session, self.window.webpage_origin.as_deref());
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
        self.view.status.changed(false);
        #[cfg(all(exact_native, not(exact_core_no_std)))]
        self.collect_dialog_commands();
        #[cfg(not(exact_core_no_std))]
        self.collect_host_commands();
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        self.attach_write_sources(&mut writes[start_write..], &write_pcs);
        self.apply_window_commit(did_route_change, did_reset, opened_windows);
        self.window.surface_messages.extend(surface_messages);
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
                    .entity_key(url, reuse_override, self.window.webpage_origin.as_deref())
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
            let issued_epoch = self.window.seen_auth_epoch;
            #[cfg(exact_core_no_std)]
            let issued_epoch = 0u64;
            self.window.intents.push(WindowIntent::Open {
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

    /// Single-pass ordered host command drain (`setScheme`, `focus`, `blur`) gated behind
    /// `SELECT & HOST_COMMANDS != 0` so `apps/hello` pays `+0 B` (`LLP 1258.001` D3, `P9`).
    #[cfg(not(exact_core_no_std))]
    pub(super) fn collect_host_commands(&mut self) {
        if const { SELECT & exact_core_plan::HOST_COMMANDS == 0 } {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let drained =
            session.drain_matching_commands(|name| matches!(name, "setScheme" | "focus" | "blur"));
        if drained.is_empty() {
            return;
        }
        let session_id = self.view.scene.session();
        for (name, args) in drained {
            match name.as_str() {
                "setScheme" => {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        continue;
                    };
                    let scheme = match raw.trim().to_ascii_lowercase().as_str() {
                        "light" => 1u8,
                        "dark" => 2u8,
                        "system" | "auto" | "" => 0u8,
                        _ => continue,
                    };
                    if let Some(app) = self.window.app.as_ref() {
                        app.set_app_scheme(session_id, scheme);
                    } else {
                        self.window.local_app_scheme = scheme;
                    }
                    self.window
                        .pending_host_commands
                        .push(PendingHostCommand::SetScheme(scheme));
                }
                "focus" => {
                    if let Some(id) = args
                        .first()
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        self.window
                            .pending_host_commands
                            .push(PendingHostCommand::FocusId(id.to_owned()));
                    }
                }
                "blur" => {
                    self.window
                        .pending_host_commands
                        .push(PendingHostCommand::Blur);
                }
                _ => {}
            }
        }
    }

    /// Resolve pending host commands (`focus("id")` against post-projection `id -> node` map)
    /// in exact authored order (`LLP 1258.001` D3).
    #[cfg(not(exact_core_no_std))]
    pub(super) fn resolve_host_commands(&mut self, numbers: &exact_core::scene_names::NodeNumbers) {
        if const { SELECT & exact_core_plan::HOST_COMMANDS == 0 } {
            return;
        }
        self.collect_host_commands();
        let pending = core::mem::take(&mut self.window.pending_host_commands);
        if pending.is_empty() {
            return;
        }
        let has_focus = pending
            .iter()
            .any(|c| matches!(c, PendingHostCommand::FocusId(_)));
        let by_id = if has_focus {
            let mut map = alloc::collections::BTreeMap::new();
            if let Some(session) = self.session.as_ref() {
                let reader = session.reader();
                let mut stack: Vec<_> = self.view.sites.roots.iter().copied().rev().collect();
                while let Some(slot) = stack.pop() {
                    if let Some(row) = reader.get(slot) {
                        if let Ok(Some(id)) = row
                            .properties
                            .owned(exact_core::scene_delta::StringProperty::Id)
                        {
                            if let Some(node) = numbers.held(slot).or_else(|| reader.number(slot)) {
                                map.entry(id).or_insert(node);
                            }
                        }
                    }
                    let order = reader.child_order(slot);
                    for i in (0..order.len()).rev() {
                        if let Some(child) = order.get(i) {
                            stack.push(child);
                        }
                    }
                }
            }
            map
        } else {
            alloc::collections::BTreeMap::new()
        };
        for cmd in pending {
            match cmd {
                PendingHostCommand::SetScheme(s) => {
                    self.window
                        .resolved_host_commands
                        .push(HostCommand::SetScheme(s));
                }
                PendingHostCommand::FocusId(id) => {
                    if let Some(&node) = by_id.get(&id) {
                        self.window
                            .resolved_host_commands
                            .push(HostCommand::Focus(node));
                    }
                }
                PendingHostCommand::Blur => {
                    self.window.resolved_host_commands.push(HostCommand::Blur);
                }
            }
        }
    }

    /// Current shared app-level scheme preference (`0 = system`, `1 = light`, `2 = dark`).
    #[cfg(not(exact_core_no_std))]
    pub fn app_scheme(&self) -> u8 {
        if let Some(app) = self.window.app.as_ref() {
            app.app_scheme()
        } else {
            self.window.local_app_scheme
        }
    }

    /// Drain resolved host commands on command-only turns (when `take_revision` returned `None`)
    /// or after revision acknowledgement (`LLP 1258.001` D3).
    #[cfg(not(exact_core_no_std))]
    pub fn take_host_commands(&mut self) -> Vec<HostCommand> {
        if const { SELECT & exact_core_plan::HOST_COMMANDS == 0 } {
            return Vec::new();
        }
        let numbers = self.view.numbers.clone();
        self.resolve_host_commands(&numbers);
        core::mem::take(&mut self.window.resolved_host_commands)
    }

    /// Drain host commands bound to an acknowledged revision (in exact post-apply order).
    #[cfg(not(exact_core_no_std))]
    pub fn take_acknowledged_host_commands(
        &mut self,
        shown: exact_scene::Acknowledgement,
    ) -> Vec<HostCommand> {
        if const { SELECT & exact_core_plan::HOST_COMMANDS == 0 } {
            return Vec::new();
        }
        let mut out = match self.window.in_flight_host_commands.take() {
            Some((ack, cmds)) if ack == shown => cmds,
            Some(other) => {
                self.window.in_flight_host_commands = Some(other);
                Vec::new()
            }
            None => Vec::new(),
        };
        if !self.window.resolved_host_commands.is_empty() {
            out.append(&mut self.window.resolved_host_commands);
        }
        out
    }

    /// Collect and deliver any host commands on action turns.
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
        let issued_epoch = self.window.seen_auth_epoch;
        #[cfg(exact_core_no_std)]
        let issued_epoch = 0u64;
        for (url, target_id, reuse) in opened_windows {
            self.window.intents.push(WindowIntent::Open {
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
        let id = self.view.numbers.resolve(&session.reader(), node)?;
        let (offset, maximum) = session.observed_window_position(id)?;
        Some(ScrollPosition { offset, maximum })
    }

    /// Safe scroll-offset interval over which active drag/deceleration frames
    /// need not wake the engine.
    pub fn scroll_quiet_interval(&self, node: u32) -> Option<(f64, f64)> {
        let session = self.session.as_ref()?;
        let id = self.view.numbers.resolve(&session.reader(), node)?;
        if !matches!(
            self.view.sites.site(session.core(), id),
            Some((Kind::Scroll, _))
        ) {
            return None;
        }
        if session.handler(id, exact_plan::EventKind::Scroll).is_some() {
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
        self.view.sites.field_policy = true;
    }

    #[cfg(exact_native)]
    pub fn install_field_submit(&mut self) {
        self.view.sites.submit = true;
    }

    #[cfg(exact_native)]
    pub fn install_key_receiver(&mut self) {
        self.view.key_receiver_installed = true;
    }

    #[cfg(exact_native)]
    pub fn install_hover_receiver(&mut self) {
        self.view.sites.hover = true;
    }

    #[cfg(exact_native)]
    pub fn install_gesture_receiver(&mut self) {}

    #[cfg(exact_native)]
    pub fn key_payload_bound(
        &self,
    ) -> Option<fn(exact_scene::NativeEvent, usize) -> Result<(), &'static str>> {
        self.view.key_receiver_installed.then_some(check_key_bytes)
    }

    #[cfg(exact_native)]
    pub fn native_decision(&self) -> exact_scene::NativeDecision {
        self.view.native_decision
    }

    #[cfg(exact_native)]
    pub fn live_alert_target(&self, target: Target) -> bool {
        self.view
            .scene
            .snapshot()
            .item(target.node)
            .is_some_and(|item| item.node.generation == target.generation)
    }

    /// Update or clear a replaced image node's host-reported natural size in points.
    pub fn set_image_intrinsic(&mut self, node: u32, size: Option<(f32, f32)>) -> Verdict {
        let Some(session) = &mut self.session else {
            return Verdict::Ended;
        };
        let Some(id) = self.view.numbers.resolve(&session.reader(), node) else {
            return Verdict::Dropped;
        };
        let is_image = self
            .view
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
                    self.host
                        .image_intrinsics
                        .insert((node, id.generation), Some(dim));
                }
                None => {
                    self.host.image_intrinsics.remove(&(node, id.generation));
                }
            }
        }
        self.view.status.changed(false);
        Verdict::Accepted
    }
}

fn secure(control: Option<&str>) -> bool {
    control.is_some_and(|c| c.eq_ignore_ascii_case("password"))
}

#[path = "input_scroll.rs"]
mod input_scroll;

#[cfg(exact_native)]
#[path = "gesture_commit.rs"]
mod gesture_commit;
