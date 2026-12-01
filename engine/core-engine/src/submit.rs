//! Captured Return addresses the published field and its live mount.
use super::*;
use exact_kernel::{NodeType, PropId};
use exact_plan::{BindingKind, EventKind, NodesId};
use exact_scene::flag;

pub(super) struct Receiver {
    epoch: reply_authority::ReplyEpoch,
    pub captured: bool,
    pub refused: Vec<u64>,
    #[cfg(all(test, debug_assertions))]
    pub held_visits: usize,
    composing: std::collections::BTreeMap<u32, (u32, u32, String)>,
}
impl Receiver {
    pub fn new(epoch: reply_authority::ReplyEpoch) -> Self {
        Self {
            epoch,
            captured: false,
            refused: Vec::new(),
            #[cfg(all(test, debug_assertions))]
            held_visits: 0,
            composing: Default::default(),
        }
    }
    /// Prepare the displayed strings and identify retired mounts. Retire them only
    /// after the publisher accepts these tables.
    pub fn hold_text<const DATA: bool, const SELECT: u8>(
        &mut self,
        tables: &mut exact_scene::Tables,
        numbers: &exact_core::scene_names::NodeNumbers,
        session: &Session<'_, DATA, SELECT>,
    ) -> Vec<u32> {
        let mut retired = Vec::new();
        if self.composing.is_empty() {
            return retired;
        }
        let reader = session.reader();
        for (&node, (generation, _, text)) in &self.composing {
            #[cfg(all(test, debug_assertions))]
            {
                self.held_visits += 1;
            }
            if numbers.target(&reader, node, *generation).is_none() {
                retired.push(node);
            } else if let Some((_, value)) = tables.sides.texts.get_mut(&u64::from(node)) {
                value.clone_from(text);
            }
        }
        retired
    }
    pub fn retire(&mut self, retired: Vec<u32>) {
        for node in retired {
            self.composing.remove(&node);
        }
    }
}

pub(super) fn field_flags(plan: &Plan, site: exact_core_plan::Site<'_>) -> u32 {
    let node = plan.node(NodesId(site.declaration));
    let mut flags = flag::FIELDPOLICY;
    if let Some(b) = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == BindingKind::Prop && b.id == PropId::Value as u16)
    {
        flags |= if exact_core_link::is_literal(plan, plan.code(b.expr)) {
            flag::FIELDLITERAL
        } else {
            flag::FIELDCOMPUTED
        };
    }
    for id in node.handlers.iter() {
        flags |= match plan.handler(id).event {
            EventKind::Focus => flag::FIELDFOCUS,
            EventKind::Blur => flag::FIELDBLUR,
            EventKind::Input => flag::FIELDINPUT,
            EventKind::Change => flag::FIELDCHANGE,
            EventKind::Submit if site.node_type == NodeType::TextInput as u8 => flag::FIELDSUBMIT,
            _ => 0,
        }
    }
    flags
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u8> ShownInputs
    for CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn shown_identity(&mut self) -> ShownIdentity {
        self.receiver.captured = true;
        ShownIdentity {
            construction: self.receiver.epoch.construction(self.scene.session()),
        }
    }
    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        if let Err(v) = self.receiver.epoch.check_construction(
            self.scene.session(),
            &identity.construction,
            |_| true,
        ) {
            return v;
        }
        if !self.receiver.captured {
            return Verdict::StaleGeneration;
        }
        let (input, secure) = input.into().into_parts();
        let event = match input {
            Event::Submit { .. } if !self.sites.submit => return Verdict::AppRefused,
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
        self.enqueue(event, secure, true)
    }
}
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u8>
    CoreEngine<'_, DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn admit_shown_input(
        &mut self,
        event: Event,
        captured: bool,
    ) -> Result<Event, Verdict> {
        if !captured
            && self.receiver.captured
            && matches!(event, Event::Shown { .. } | Event::Native { .. })
        {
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
            Event::Submit { target } if captured => {
                Err(self.submit_field(revision, generation, target))
            }
            Event::Native { target, kind, .. } if captured => {
                if revision != target.revision
                    || generation != target.generation
                    || self.navigable(target).is_none()
                    || !(kind == exact_scene::NativeEvent::Navigate || field_event(kind))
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
                && self.scene.snapshot().inert(record.node)
            {
                self.receiver.composing.remove(&record.node);
                self.publication.changed(true);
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
                        .scene
                        .snapshot()
                        .row::<exact_scene::Text>(record.node)
                        .map_or("", |(_, t)| t.as_str());
                    (target.generation, record.interaction, held.into())
                });
            return Verdict::Accepted;
        }
        if composition && self.receiver.composing.remove(&record.node).is_some() {
            self.publication.changed(true);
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
    fn submit_field(&mut self, revision: u64, generation: u32, target: Target) -> Verdict {
        if !self.sites.submit {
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

fn field_event(_kind: exact_scene::NativeEvent) -> bool {
    #[cfg(exact_canvas_field_events)]
    return matches!(
        _kind,
        exact_scene::NativeEvent::Focus | exact_scene::NativeEvent::Blur
    );
    #[cfg(not(exact_canvas_field_events))]
    false
}
