//! Captured Return and shown inputs address the published field and its live mount.
use super::*;
#[cfg(exact_native)]
use exact_plan::{BindingKind, EventKind, NodesId, Opcode, Operand};
#[cfg(exact_native)]
use exact_scene::flag;
#[cfg(exact_native)]
use exact_schema::{NodeType, PropId};

pub(super) struct Receiver {
    pub(super) epoch: reply_authority::ReplyEpoch,
    pub captured: bool,
    #[cfg(exact_native)]
    pub refused: Vec<u64>,
    #[cfg(all(test, debug_assertions, exact_native))]
    pub held_visits: usize,
    #[cfg(exact_native)]
    composing: std::collections::BTreeMap<u32, (u32, u32, String)>,
}
impl Receiver {
    pub fn new(epoch: reply_authority::ReplyEpoch) -> Self {
        Self {
            epoch,
            captured: false,
            #[cfg(exact_native)]
            refused: Vec::new(),
            #[cfg(all(test, debug_assertions, exact_native))]
            held_visits: 0,
            #[cfg(exact_native)]
            composing: Default::default(),
        }
    }
    #[cfg(exact_native)]
    pub fn has_composing(&self) -> bool {
        !self.composing.is_empty()
    }
    /// Prepare the displayed strings and identify retired mounts. Retire them only
    /// after the publisher accepts these tables.
    #[cfg(exact_native)]
    pub fn hold_text<const DATA: bool, const SELECT: u32>(
        &mut self,
        tables: &mut exact_scene::Tables,
        numbers: &exact_core::scene_names::NodeNumbers,
        session: &Session<DATA, SELECT>,
    ) -> Vec<u32> {
        let mut retired = Vec::new();
        if self.composing.is_empty() {
            return retired;
        }
        for (&node, (generation, _, text)) in &self.composing {
            #[cfg(all(test, debug_assertions))]
            {
                self.held_visits += 1;
            }
            if session.shown_target(numbers, node, *generation).is_none() {
                retired.push(node);
            } else if let Some((_, value)) = tables.sides.texts.get_mut(&u64::from(node)) {
                value.clone_from(text);
            }
        }
        retired
    }
    #[cfg(exact_native)]
    pub fn retire(&mut self, retired: Vec<u32>) {
        for node in retired {
            self.composing.remove(&node);
        }
    }
}

#[cfg(exact_native)]
fn is_literal(plan: &Plan, code: &[u8]) -> bool {
    let mut bodies = vec![code];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(mut body) = bodies.pop() {
        while !body.is_empty() {
            let Some((&tag, rest)) = body.split_first() else {
                return false;
            };
            let Some(op) = Opcode::from_wire(tag) else {
                return false;
            };
            body = rest;
            let mut arg0 = 0u32;
            for (index, operand) in op.operands().iter().enumerate() {
                let width = match operand {
                    Operand::U8 | Operand::Enum(_) => 1,
                    Operand::U16 => 2,
                    Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                    Operand::F64 => 8,
                };
                if body.len() < width {
                    return false;
                }
                if index == 0 && width == 4 {
                    arg0 = u32::from_le_bytes(body[..4].try_into().unwrap());
                }
                body = &body[width..];
            }
            match op {
                Opcode::Number
                | Opcode::Bool
                | Opcode::Str
                | Opcode::None
                | Opcode::Unit
                | Opcode::Some
                | Opcode::Return => {}
                Opcode::LoadDerive => {
                    let Some(row) = plan.unsettled_body(arg0) else {
                        return false;
                    };
                    if seen.insert(arg0) {
                        bodies.push(plan.code(row.body));
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

#[cfg(exact_native)]
pub(super) fn native_flags<const SELECT: u32>(
    sites: &publication::Sites<SELECT>,
    site: exact_core_plan::Site,
    props: &exact_core::scene_delta::Properties,
    mut flags: u32,
) -> u32 {
    if sites.field_policy && flags & flag::EDITABLE != 0 {
        flags |= field_flags(&sites.plan, site, props, sites.submit);
    }
    if site.declaration != exact_core_plan::lists::VIEW {
        let handlers = &sites.plan.node(NodesId(site.declaration)).handlers;
        if sites.hover
            && handlers
                .iter()
                .any(|id| sites.plan.handler(id).event == EventKind::Hover)
        {
            flags |= flag::NATIVEHOVER;
        }
        // Emit `FIELDKEY`, `FIELDFOCUS`, and `FIELDBLUR` for any node declaring those handlers
        // (not only `EDITABLE` fields) so desktop/native hosts can dispatch shortcuts and
        // focus/blur on buttons, controls, and containers (`LLP 1258.001` D3).
        for id in handlers.iter() {
            match sites.plan.handler(id).event {
                EventKind::Key => flags |= flag::FIELDKEY,
                EventKind::Focus => flags |= flag::FIELDFOCUS,
                EventKind::Blur => flags |= flag::FIELDBLUR,
                _ => {}
            }
        }
    }
    flags
}

#[cfg(exact_native)]
pub(super) fn field_flags(
    plan: &Plan,
    site: exact_core_plan::Site,
    props: &exact_core::scene_delta::Properties,
    submit: bool,
) -> u32 {
    let node = plan.node(NodesId(site.declaration));
    let mut flags = flag::FIELDPOLICY;
    if let Some(b) = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == BindingKind::Prop && b.id == PropId::Value as u16)
    {
        flags |= if is_literal(plan, plan.code(b.expr)) {
            flag::FIELDLITERAL
        } else {
            flag::FIELDCOMPUTED
        };
    }
    flags |= match props.flag(PropId::Editable as u16) {
        None => 0,
        Some(true) => flag::FIELDEDITABLE,
        Some(false) => flag::FIELDREADONLY,
    };
    for id in node.handlers.iter() {
        flags |= match plan.handler(id).event {
            EventKind::Focus => flag::FIELDFOCUS,
            EventKind::Blur => flag::FIELDBLUR,
            EventKind::Input => flag::FIELDINPUT,
            EventKind::Change => flag::FIELDCHANGE,
            EventKind::Key => flag::FIELDKEY,
            EventKind::Submit if submit && site.node_type == NodeType::TextInput as u8 => {
                flag::FIELDSUBMIT
            }
            _ => 0,
        }
    }
    flags
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> ShownInputs
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn shown_identity(&mut self) -> ShownIdentity {
        self.receiver.captured = true;
        ShownIdentity {
            construction: self.receiver.epoch.construction(self.view.scene.session()),
        }
    }
    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        self.queue_shown(identity, revision, generation, input.into(), None)
    }
}
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Live node slot for native callback dispatch after target validation (or in legacy mode).
    #[cfg(exact_native)]
    pub(super) fn live_native_slot(
        &self,
        target: Target,
        check_disabled: bool,
    ) -> Option<exact_core::SlotId> {
        let session = self.session.as_ref()?;
        let id = session.shown_target(&self.view.numbers, target.node, target.generation)?;
        let reader = session.reader();
        if check_disabled && self.view.slot_disabled(&reader, id) {
            return None;
        }
        if self.view.slot_inert(&reader, id) {
            return None;
        }
        Some(id)
    }

    /// True when the published scene node is a `Kind::NativeView`.
    #[cfg(exact_native)]
    pub(super) fn is_native_view_node(&self, node: u32) -> bool {
        self.view
            .scene
            .snapshot()
            .item(node)
            .is_some_and(|i| i.node.kind == exact_scene::Kind::NativeView as u32)
    }

    /// Live node slot for native exit (`Blur`, `HoverLeave`) and lifecycle (`Load`, `Message`)
    /// callbacks on `Kind::NativeView`, which must still land when a native view becomes
    /// `disabled` or `inert` so Contract hover/focus/lifecycle state never strands.
    #[cfg(exact_native)]
    pub(super) fn live_native_slot_or_view_exit(
        &self,
        target: Target,
        check_disabled: bool,
        allow_view_exit: bool,
    ) -> Option<exact_core::SlotId> {
        if allow_view_exit && self.is_native_view_node(target.node) {
            return self.session.as_ref()?.shown_target(
                &self.view.numbers,
                target.node,
                target.generation,
            );
        }
        self.live_native_slot(target, check_disabled)
    }

    /// Mounted `Kind::NativeView` target check for exit/lifecycle callbacks (`Blur`, `HoverLeave`,
    /// `Load`, `Message`) that still land across `disabled`/`inert` transitions.
    #[cfg(exact_native)]
    fn displayed_native_view_exit(&self, target: Target) -> Option<exact_core::SlotId> {
        self.displayed(target, |scene, t| {
            let held = scene.header.revision;
            t.revision != 0
                && t.revision <= held
                && scene.item(t.node).is_some_and(|i| {
                    i.node.generation == t.generation
                        && i.node.kind == exact_scene::Kind::NativeView as u32
                })
        })
    }

    /// Like [`Self::navigable`], also checking live interactive eligibility (`pointer-events` not
    /// `none`, not disabled, not inert — including unacknowledged dirty mutations on unrouted
    /// plans) for `Kind::NativeView` pointer/control callbacks while leaving ordinary controls
    /// and exit/keyboard/lifecycle events unaffected.
    #[cfg(exact_native)]
    fn navigable_native_view_pointer(&self, target: Target) -> Option<exact_core::SlotId> {
        let id = self.navigable(target)?;
        if !self.is_native_view_node(target.node) {
            return Some(id);
        }
        if self
            .view
            .scene
            .snapshot()
            .row::<exact_scene::Effect>(target.node)
            .is_some_and(|(ef, _)| ef.interactive == 0)
        {
            return None;
        }
        let session = self.session.as_ref()?;
        let reader = session.reader();
        if self.view.slot_disabled(&reader, id)
            || self.view.slot_inert(&reader, id)
            || reader
                .extended(id)
                .is_some_and(|ext| ext.interactive == Some(false))
        {
            return None;
        }
        Some(id)
    }

    /// Dispatch an input already checked against a companion scene publisher.
    pub fn dispatch_published_shown(
        &mut self,
        identity: ShownIdentity,
        target: exact_scene::Target,
        event: Event,
        accepts: impl FnOnce(&Self, exact_scene::Target) -> bool,
    ) -> Verdict {
        if let Err(v) = self.receiver.epoch.check_construction(
            self.view.scene.session(),
            &identity.construction,
            |_| true,
        ) {
            return v;
        }
        if !self.receiver.captured {
            return Verdict::StaleGeneration;
        }
        if !self.queue.is_empty() {
            return Verdict::OutOfOrder;
        }
        #[cfg(exact_native)]
        match &event {
            Event::Submit { target: submit } => {
                if !self.view.sites.submit {
                    return Verdict::AppRefused;
                }
                if *submit != target || !accepts(self, target) {
                    return Verdict::Dropped;
                }
                let Some(id) = self.live_native_slot(target, true) else {
                    return Verdict::Dropped;
                };
                if self
                    .session
                    .as_ref()
                    .and_then(|s| s.handler(id, EventKind::Submit))
                    .is_none()
                {
                    return Verdict::Dropped;
                }
                let mut writes = Vec::new();
                let verdict = self.deliver_action(id, EventKind::Submit, None, &mut writes);
                self.record(Cause::Event(Event::Submit { target }), verdict, writes);
                return verdict;
            }
            Event::Native { kind, value, .. } => {
                if *kind == exact_scene::NativeEvent::Key {
                    if !self.view.key_receiver_installed {
                        return Verdict::AppRefused;
                    }
                    if value.len() > MAX_NATIVE_KEY_BYTES {
                        return Verdict::AppRefused;
                    }
                }
                if matches!(
                    kind,
                    exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave
                ) && !self.view.sites.hover
                {
                    return Verdict::AppRefused;
                }
            }
            _ => {}
        }
        if !accepts(self, target) {
            return Verdict::Dropped;
        }
        let posted = self.enqueue(event, false, true);
        if posted != Verdict::Queued {
            return posted;
        }
        self.run()
    }

    pub(super) fn queue_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: ShownInput,
        arrival: Option<Arrival>,
    ) -> Verdict {
        if let Err(v) = self.receiver.epoch.check_construction(
            self.view.scene.session(),
            &identity.construction,
            |_| true,
        ) {
            return v;
        }
        if !self.receiver.captured {
            return Verdict::StaleGeneration;
        }
        let (input, secure) = input.into_parts();
        let event = match input {
            #[cfg(exact_native)]
            Event::Submit { .. } if !self.view.sites.submit => return Verdict::AppRefused,
            #[cfg(exact_native)]
            Event::Native {
                kind: exact_scene::NativeEvent::Key,
                ref value,
                ..
            } if self.view.key_receiver_installed && value.len() > MAX_NATIVE_KEY_BYTES => {
                return Verdict::AppRefused;
            }
            Event::Observed { record, .. } => {
                if record.kind != exact_scene::Observed::Composition as u32 {
                    return Verdict::AppRefused;
                }
                if record.revision != revision || record.node_generation != generation {
                    return Verdict::Dropped;
                }
                input
            }
            event => Event::Shown {
                revision,
                generation,
                input: Box::new(event),
            },
        };
        self.push_input(
            event,
            secure,
            true,
            arrival,
            clock_arm::PostedOrder::Arrival,
        )
    }

    pub(super) fn admit_shown_input(
        &mut self,
        event: Event,
        captured: bool,
    ) -> Result<Event, Verdict> {
        let is_shown = matches!(event, Event::Shown { .. });
        #[cfg(exact_native)]
        let is_shown = is_shown || matches!(event, Event::Native { .. });
        if !captured && self.receiver.captured && is_shown {
            return Err(Verdict::WrongSession);
        }
        let Event::Shown {
            revision,
            generation,
            input,
        } = event
        else {
            return Ok(event);
        };
        match *input {
            #[cfg(exact_native)]
            Event::Submit { target } if captured => {
                Err(self.submit_field(revision, generation, target))
            }
            #[cfg(exact_native)]
            Event::Native { target, kind, .. } if captured => {
                if kind == exact_scene::NativeEvent::Key && !self.view.key_receiver_installed {
                    return Err(Verdict::AppRefused);
                }
                if matches!(
                    kind,
                    exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave
                ) && !self.view.sites.hover
                {
                    return Err(Verdict::AppRefused);
                }
                let is_native_view = self.is_native_view_node(target.node);
                let allowed = matches!(
                    kind,
                    exact_scene::NativeEvent::Navigate
                        | exact_scene::NativeEvent::Activate
                        | exact_scene::NativeEvent::Close
                        | exact_scene::NativeEvent::RequestClose
                        | exact_scene::NativeEvent::Focus
                        | exact_scene::NativeEvent::Blur
                        | exact_scene::NativeEvent::Key
                        | exact_scene::NativeEvent::HoverEnter
                        | exact_scene::NativeEvent::HoverLeave
                        | exact_scene::NativeEvent::SwipeRight
                        | exact_scene::NativeEvent::SwipeLeft
                        | exact_scene::NativeEvent::DetentRelease
                        | exact_scene::NativeEvent::HeightRelease
                        | exact_scene::NativeEvent::TransformRelease
                        | exact_scene::NativeEvent::DoubleTap
                        | exact_scene::NativeEvent::LongPress
                        | exact_scene::NativeEvent::PanRelease
                        | exact_scene::NativeEvent::ReorderDrop
                        | exact_scene::NativeEvent::Contextmenu
                        | exact_scene::NativeEvent::ControlInput
                        | exact_scene::NativeEvent::ControlChange
                ) || (is_native_view
                    && matches!(
                        kind,
                        exact_scene::NativeEvent::Load
                            | exact_scene::NativeEvent::Message
                            | exact_scene::NativeEvent::Submit
                    ))
                    || field_event(kind);
                let checks_pointer = matches!(
                    kind,
                    exact_scene::NativeEvent::Navigate
                        | exact_scene::NativeEvent::Activate
                        | exact_scene::NativeEvent::HoverEnter
                        | exact_scene::NativeEvent::SwipeRight
                        | exact_scene::NativeEvent::SwipeLeft
                        | exact_scene::NativeEvent::DetentRelease
                        | exact_scene::NativeEvent::HeightRelease
                        | exact_scene::NativeEvent::TransformRelease
                        | exact_scene::NativeEvent::DoubleTap
                        | exact_scene::NativeEvent::LongPress
                        | exact_scene::NativeEvent::PanRelease
                        | exact_scene::NativeEvent::ReorderDrop
                        | exact_scene::NativeEvent::Contextmenu
                        | exact_scene::NativeEvent::ControlInput
                        | exact_scene::NativeEvent::ControlChange
                        | exact_scene::NativeEvent::Submit
                );
                let is_native_view_exit_or_lifecycle = is_native_view
                    && matches!(
                        kind,
                        exact_scene::NativeEvent::Blur
                            | exact_scene::NativeEvent::HoverLeave
                            | exact_scene::NativeEvent::Load
                            | exact_scene::NativeEvent::Message
                    );
                let admitted_target = if is_native_view_exit_or_lifecycle {
                    self.displayed_native_view_exit(target)
                } else if checks_pointer {
                    self.navigable_native_view_pointer(target)
                } else {
                    self.navigable(target)
                };
                if revision != target.revision
                    || generation != target.generation
                    || admitted_target.is_none()
                    || !allowed
                {
                    return Err(Verdict::Dropped);
                }
                Ok(*input)
            }
            _ => Ok(Event::Shown {
                revision,
                generation,
                input,
            }),
        }
    }
    #[cfg(exact_native)]
    pub(super) fn field_observation(
        &mut self,
        record: Observation,
        phase: exact_scene::Phase,
        text: &str,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        use exact_scene::{Observed, Phase};
        let target = Target::new(record.revision, record.node, record.node_generation);
        let composition = record.kind == Observed::Composition as u32;
        let terminal = matches!(phase, Phase::Completed | Phase::Cancelled);
        let same = self
            .receiver
            .composing
            .get(&record.node)
            .map(|(g, i, _)| (*g, *i) == (target.generation, record.interaction));
        if self
            .displayed(target, exact_scene::Snapshot::accepts_target)
            .is_none()
        {
            if composition
                && terminal
                && same == Some(true)
                && self.view.scene.snapshot().inert(record.node)
            {
                self.receiver.composing.remove(&record.node);
                self.view.status.changed(true);
            }
            return Verdict::Dropped;
        }
        if same == Some(false) {
            return Verdict::Dropped;
        }
        if composition && !terminal {
            self.receiver
                .composing
                .entry(record.node)
                .or_insert_with(|| {
                    let held = self
                        .view
                        .scene
                        .snapshot()
                        .row::<exact_scene::Text>(record.node)
                        .map_or("", |(_, t)| t.as_str());
                    (target.generation, record.interaction, held.into())
                });
            return Verdict::Accepted;
        }
        if composition && self.receiver.composing.remove(&record.node).is_some() {
            self.view.status.changed(true);
        }
        if phase == Phase::Cancelled {
            return Verdict::Accepted;
        }
        self.dispatch(
            &mut Event::Text {
                node: record.node,
                text: text.into(),
            },
            writes,
        )
    }
    #[cfg(exact_native)]
    fn submit_field(&mut self, revision: u64, generation: u32, target: Target) -> Verdict {
        if !self.view.sites.submit {
            return Verdict::AppRefused;
        }
        if revision != target.revision
            || generation != target.generation
            || self.receiver.refused.binary_search(&revision).is_ok()
        {
            return Verdict::Dropped;
        }
        let Some(id) = self.displayed(target, |scene, t| {
            scene.accepts_target(t) && scene.field_accepts_submit(t.node)
        }) else {
            return Verdict::Dropped;
        };
        if self
            .session
            .as_ref()
            .and_then(|s| s.handler(id, EventKind::Submit))
            .is_none()
        {
            return Verdict::Dropped;
        }
        let mut writes = Vec::new();
        let verdict = self.deliver_action(id, EventKind::Submit, None, &mut writes);
        self.record(Cause::Event(Event::Submit { target }), verdict, writes);
        verdict
    }
}

#[cfg(exact_native)]
fn field_event(_kind: exact_scene::NativeEvent) -> bool {
    #[cfg(exact_canvas_field_events)]
    return matches!(
        _kind,
        exact_scene::NativeEvent::Focus | exact_scene::NativeEvent::Blur
    );
    #[cfg(not(exact_canvas_field_events))]
    false
}
