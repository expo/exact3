//! The native carrier installs only the readers selected by its plan.
use super::*;
use exact_kernel::{NodeRef, NodeType, PropId, RowValue, StyleId};
use exact_plan::{BindingKind, EventKind};
use exact_scene::{flag, NativeEvent, Target};

#[path = "field_completion.rs"]
pub(super) mod field_completion;
#[path = "field_submit.rs"]
pub(super) mod field_submit;

type FieldPolicy<S> = fn(&Runner<S>, &NodeRef<'_>, Option<field_submit::Receive<S>>) -> u32;
type Key<S> = fn(&mut Interim<S>, Target, String) -> Verdict;
type Hover<S> = fn(&mut Interim<S>, Target, bool) -> Verdict;
type GestureCommit<S> = fn(&mut Interim<S>, Target, NativeEvent, String) -> Verdict;
type Dispatch<S> = fn(&mut Interim<S>, Event, bool) -> Verdict;
type Admit<S> = fn(&mut Interim<S>, Target) -> Result<(), Verdict>;

pub(super) type FieldText<S> = fn(&mut Interim<S>, Event, Node, String, bool) -> Verdict;
pub(super) type FieldObservation<S> =
    fn(&mut Interim<S>, &Event, bool, Option<&dyn CompanionInput<S>>, &mut u32) -> Option<Verdict>;

type Capture<S> = fn(&mut Interim<S>, &Event, PrivacyCheck) -> bool;

#[derive(Clone, Copy)]
pub(super) enum PrivacyCheck {
    Posting,
    Delivery,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum FieldStamps {
    #[default]
    None,
    Selected,
    Carried,
}

type HoverPolicy<S> = fn(&Runner<S>, u32) -> bool;
pub type KeyBound = fn(NativeEvent, usize) -> Result<(), &'static str>;

macro_rules! checked {
    ($engine:expr, $comparison:ident, $passes:expr) => {{
        let passes = $passes;
        #[cfg(test)]
        let passes = passes || $engine.native_seed() == crate::native_tests::Seed::$comparison;
        passes
    }};
}

pub(super) struct InputSlots<S: Answering> {
    field: Option<FieldPolicy<S>>,
    text: Option<FieldText<S>>,
    key: Option<Key<S>>,
    hover: Option<Hover<S>>,
    gesture_commit: Option<GestureCommit<S>>,
    hover_policy: Option<HoverPolicy<S>>,
    dispatch: Option<Dispatch<S>>,
    admit: Option<Admit<S>>,
    pub(super) submit: Option<field_submit::Receive<S>>,
    pub(super) fields: Option<Box<dyn field_edit_queue::FieldProgress<S>>>,
    pub(super) capture: Option<Capture<S>>,
    pub(super) capture_live_type: bool,
    pub(super) field_stamps: FieldStamps,
    pub(super) legacy_privacy: Option<posted::LegacyPrivacy<S>>,
    pub(super) mask: Option<record::RecordMask<S>>,
    pub(super) legacy_before: Option<Box<[Event]>>,
    pub(super) companion_secure: bool,
    #[cfg(test)]
    pub(super) reader_fallback: [usize; 2],
    #[cfg(all(test, debug_assertions))]
    pub(super) live_reads: std::cell::Cell<[usize; 3]>,
    #[cfg(test)]
    pub(super) capture_reads: [usize; 3],
    #[cfg(test)]
    pub(super) legacy_edit_visits: [std::cell::Cell<usize>; 2],
    #[cfg(test)]
    pub(super) stamp_count_reads: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(super) allow_blocked_hover: bool,
}

impl<S: Answering> Default for InputSlots<S> {
    fn default() -> Self {
        Self {
            field: None,
            text: None,
            key: None,
            hover: None,
            gesture_commit: None,
            hover_policy: None,
            dispatch: None,
            admit: None,
            submit: None,
            fields: None,
            capture: None,
            capture_live_type: false,
            field_stamps: FieldStamps::None,
            legacy_privacy: None,
            mask: None,
            legacy_before: None,
            companion_secure: false,
            #[cfg(test)]
            reader_fallback: [0; 2],
            #[cfg(all(test, debug_assertions))]
            live_reads: Default::default(),
            #[cfg(test)]
            capture_reads: [0; 3],
            #[cfg(test)]
            legacy_edit_visits: Default::default(),
            #[cfg(test)]
            stamp_count_reads: Default::default(),
            #[cfg(test)]
            allow_blocked_hover: false,
        }
    }
}

/// A computed field type can change during delivery. An absent type or a
/// literal plain type cannot acquire secure entry through a view update.
fn may_have_secure_fields(plan: &Plan) -> bool {
    use exact_plan::{Opcode, StrId};

    plan.nodes
        .iter()
        .filter(|node| node.node_type == NodeType::TextInput as u8)
        .flat_map(|node| node.bindings.iter())
        .map(|id| plan.binding(id))
        .filter(|binding| binding.kind == BindingKind::Prop && binding.id == PropId::Type as u16)
        .any(|binding| {
            let (code, _) = plan.read_code(plan.code(binding.expr));
            match code {
                [op, a, b, c, d, ret]
                    if *op == Opcode::Str as u8 && *ret == Opcode::Return as u8 =>
                {
                    let id = StrId(u32::from_le_bytes([*a, *b, *c, *d]));
                    plan.str(id).eq_ignore_ascii_case("password")
                }
                _ => true,
            }
        })
}

impl<S: Answering> InputSlots<S> {
    pub(super) fn flags<'a>(
        &self,
        runner: &'a Runner<S>,
    ) -> Option<impl Fn(&NodeRef<'_>, u32) -> u32 + use<'a, S>> {
        let (field, hover) = (self.field, self.hover_policy);
        let submit = self.submit;
        if field.is_none() && hover.is_none() {
            return None;
        }
        Some(move |node: &NodeRef<'_>, flags: u32| {
            let field = if flags & flag::EDITABLE != 0 {
                field.map_or(0, |policy| policy(runner, node, submit))
            } else {
                0
            };
            let hover = if hover.is_some_and(|policy| policy(runner, node.id)) {
                flag::NATIVEHOVER
            } else {
                0
            };
            field | hover
        })
    }
}

impl<S: Answering> Interim<S> {
    pub fn install_field_policy(&mut self) {
        self.input_slots.field = Some(field_policy);
        self.input_slots.text = Some(Self::run_selected_text);
        self.install_field_privacy();
        if self.input_slots.fields.is_none() {
            let completes = field_completion::required(&self.plan);
            if completes && self.scene.acknowledged_observation().generation == 1 {
                let generation = dialog_presentation::publication_generation(self.scene.session())
                    .unwrap_or_else(|error| panic!("{error}"));
                self.scene.restart_generation(generation);
                self.scene.republish_after_replay();
            }
            self.input_slots.fields = Some(Box::new(field_edit_queue::BoundFields::new(completes)));
        }
    }

    pub(super) fn selected_text(&self) -> Option<FieldText<S>> {
        self.input_slots.text
    }

    fn run_selected_text(
        &mut self,
        cause: Event,
        node: u32,
        text: String,
        shown_secure: bool,
    ) -> Verdict {
        let mount = self
            .runner
            .as_ref()
            .and_then(|r| r.kernel().arena().key_of(node));
        let change_only = self.runner.as_ref().is_some_and(|runner| {
            let handlers = runner.handlers_of(node);
            handlers.contains(&EventKind::Change) && !handlers.contains(&EventKind::Input)
        });
        let value = ControlValue::Text(text);
        let raw = if change_only {
            Raw::Change(value)
        } else {
            Raw::Input(value)
        };
        let deliver = |engine: &mut Self| {
            let Some(runner) = engine.runner.as_mut() else {
                return Verdict::Ended;
            };
            committed(&mut engine.at.refusal, runner.dispatch(node, raw))
        };
        let verdict = if shown_secure {
            self.private_turn(Cause::Event(record::mask_capture(cause)), deliver)
        } else {
            self.turn(Cause::Event(cause), deliver)
        };
        if let (Verdict::Accepted, Some(mount), Some(fields)) =
            (verdict, mount, &mut self.input_slots.fields)
        {
            fields.applied(node, mount.generation);
        }
        verdict
    }

    pub fn install_key_receiver(&mut self) {
        self.readers().key = Some(Self::key);
        self.install_field_privacy();
    }

    pub(super) fn install_field_privacy(&mut self) {
        if self.input_slots.capture.is_some() {
            return;
        }
        let may_be_secure = may_have_secure_fields(&self.plan);
        self.input_slots.capture = Some(Self::captures_secure_field);
        self.input_slots.capture_live_type = may_be_secure;
        self.input_slots.field_stamps = FieldStamps::Selected;
        if may_be_secure {
            self.input_slots.legacy_privacy = Some(Self::classify_legacy_posted);
        }
        self.install_record_mask();
    }

    #[doc(hidden)]
    pub fn key_payload_bound(&self) -> Option<KeyBound> {
        Some(check_key_bytes)
    }

    pub fn install_hover_receiver(&mut self) {
        self.readers().hover = Some(Self::hover);
        self.input_slots.hover_policy =
            Some(|runner, node| runner.handlers_of(node).contains(&EventKind::Hover));
    }

    /// Installs the plan-selected gesture commit receiver (`LLP 1215.003` D3, P9).
    pub fn install_gesture_receiver(&mut self) {
        self.readers().gesture_commit = Some(Self::gesture_commit);
    }

    fn readers(&mut self) -> &mut InputSlots<S> {
        let slots = &mut self.input_slots;
        slots.dispatch = Some(Self::dispatch_reader);
        slots.admit = Some(Self::check_core_reader_target);
        slots
    }

    pub(super) fn admit_reader(&mut self, target: Target) -> Result<(), Verdict> {
        let admit = self.input_slots.admit.ok_or(Verdict::AppRefused)?;
        admit(self, target)
    }

    #[doc(hidden)]
    pub fn native_reader_selected(&self, kind: NativeEvent) -> bool {
        match kind {
            NativeEvent::Key => self.input_slots.key.is_some(),
            NativeEvent::HoverEnter | NativeEvent::HoverLeave => self.input_slots.hover.is_some(),
            NativeEvent::SwipeRight
            | NativeEvent::SwipeLeft
            | NativeEvent::DetentRelease
            | NativeEvent::HeightRelease
            | NativeEvent::TransformRelease
            | NativeEvent::DoubleTap
            | NativeEvent::LongPress
            | NativeEvent::PanRelease
            | NativeEvent::ReorderDrop => self.input_slots.gesture_commit.is_some(),
            _ => false,
        }
    }

    pub(super) fn run_reader(&mut self, event: Event, shown_secure: bool) -> Verdict {
        match self.input_slots.dispatch {
            Some(dispatch) => dispatch(self, event, shown_secure),
            None => Verdict::AppRefused,
        }
    }

    #[doc(hidden)]
    pub fn native_input_flags(&self) -> Option<impl Fn(&NodeRef<'_>, u32) -> u32 + '_> {
        self.input_slots.flags(self.runner.as_ref()?)
    }

    #[inline(never)]
    fn dispatch_reader(&mut self, event: Event, shown_secure: bool) -> Verdict {
        let Event::Native {
            target,
            kind,
            request,
            value,
        } = event
        else {
            unreachable!("only native readers select a slot");
        };
        let cause = |value| {
            Cause::Event(Event::Native {
                target,
                kind,
                request,
                value,
            })
        };
        match kind {
            NativeEvent::Key => {
                let Some(receive) = self.input_slots.key else {
                    return Verdict::AppRefused;
                };
                if !self.live_reader(target, EventKind::Key) {
                    return Verdict::Dropped;
                }
                let recorded = String::new();
                #[cfg(test)]
                let recorded = if self.native_seed() == crate::native_tests::Seed::KeyRecord {
                    value.clone()
                } else {
                    recorded
                };
                #[cfg(test)]
                let shown_secure = shown_secure
                    && self.native_seed() != crate::native_tests::Seed::TextOnlyPrivacy;
                let deliver = |me: &mut Self| receive(me, target, value);
                if shown_secure {
                    self.private_turn(cause(recorded), deliver)
                } else {
                    self.turn(cause(recorded), deliver)
                }
            }
            NativeEvent::HoverEnter | NativeEvent::HoverLeave => {
                let Some(receive) = self.input_slots.hover else {
                    return Verdict::AppRefused;
                };
                if !self.live_reader(target, EventKind::Hover) {
                    return Verdict::Dropped;
                }
                let entered = kind == NativeEvent::HoverEnter;
                self.turn(cause(value), |me| receive(me, target, entered))
            }
            NativeEvent::SwipeRight
            | NativeEvent::SwipeLeft
            | NativeEvent::DetentRelease
            | NativeEvent::HeightRelease
            | NativeEvent::TransformRelease
            | NativeEvent::DoubleTap
            | NativeEvent::LongPress
            | NativeEvent::PanRelease
            | NativeEvent::ReorderDrop => {
                let Some(receive) = self.input_slots.gesture_commit else {
                    return Verdict::AppRefused;
                };
                let event_kind = gesture_event_kind(kind);
                if !self.live_reader(target, event_kind) {
                    return Verdict::Dropped;
                }
                let recorded = value.clone();
                self.turn(cause(recorded), |me| receive(me, target, kind, value))
            }
            _ => unreachable!("only a key, hover, or gesture commit selects a reader"),
        }
    }

    // The snapshot applies the publisher's coverage. The live ancestry catches
    // retirement, rebinding, and gates changed by earlier queued input.
    fn live_reader(&self, target: Target, kind: EventKind) -> bool {
        let Some(runner) = &self.runner else {
            return false;
        };
        let kernel = runner.kernel();
        #[cfg(all(test, debug_assertions))]
        let work = &self.input_slots.live_reads;
        #[cfg(all(test, debug_assertions))]
        work.update(|[reads, records, text]| [reads + 1, records, text]);
        let Some(mut node) = kernel.node(target.node) else {
            return checked!(self, ReaderLive, false);
        };
        #[cfg(all(test, debug_assertions))]
        work.update(|[reads, records, text]| {
            [
                reads + 2 + usize::from(kind == EventKind::Hover),
                records,
                text,
            ]
        });
        let blocked_hover = kind == EventKind::Hover
            && matches!(
                node.computed(StyleId::PointerEvents),
                RowValue::Enum("none")
            );
        #[cfg(test)]
        let blocked_hover = blocked_hover && !self.input_slots.allow_blocked_hover;
        if blocked_hover {
            return false;
        }
        if !checked!(
            self,
            ReaderGeneration,
            node.key.generation == target.generation
        ) || !checked!(
            self,
            ReaderDisabled,
            node.props.bool(PropId::Disabled) != Some(true)
        ) || (kind == EventKind::Key && node.node_type != NodeType::TextInput)
            || !checked!(
                self,
                ReaderHandler,
                runner.handlers_of(target.node).contains(&kind)
            )
        {
            return false;
        }
        let authored = self.scene.has_authored_inert(kernel);
        #[cfg(all(test, debug_assertions))]
        let authored =
            authored || self.native_seed() == crate::native_tests::Seed::RebuildReaderCoverage;
        if !authored {
            loop {
                #[cfg(all(test, debug_assertions))]
                work.update(|[reads, records, text]| [reads + 2, records, text]);
                if !checked!(
                    self,
                    ReaderInert,
                    node.props.bool(PropId::Inert) != Some(true)
                ) || !checked!(
                    self,
                    ReaderCovered,
                    kernel.arena().cover(node.key.index) != Some(exact_kernel::HostCover::Whole)
                ) {
                    return false;
                }
                if node.is_root {
                    return true;
                }
                #[cfg(all(test, debug_assertions))]
                work.update(|[reads, records, text]| [reads + 1, records, text]);
                let Some(parent) = node.parent.and_then(|parent| kernel.node(parent)) else {
                    return false;
                };
                node = parent;
            }
        }
        let facts = self.at.scene_facts();
        #[cfg(all(test, debug_assertions))]
        let facts = Facts {
            work: Some(work),
            ..facts
        };
        self.scene.live_control(
            kernel,
            &facts,
            Target::new(target.revision, target.node, node.key.generation),
            exact_scene::LiveInput::Control {
                authored: !checked!(self, ReaderInert, false),
                host_cover: !checked!(self, ReaderCovered, false),
            },
        )
    }

    fn key(&mut self, target: Target, value: String) -> Verdict {
        let Some(key) =
            exact_runner::KeyboardEvent::parse(&value).filter(|key| !key.key.is_empty())
        else {
            self.at.refusal = Some("key input needs a key name and a valid keyboard record".into());
            return Verdict::AppRefused;
        };
        self.reader_event(target.node, Raw::Key(key))
    }

    fn hover(&mut self, target: Target, entered: bool) -> Verdict {
        self.reader_event(target.node, Raw::Hover(entered))
    }

    fn gesture_commit(&mut self, target: Target, kind: NativeEvent, value: String) -> Verdict {
        if kind == NativeEvent::ReorderDrop {
            let Some(p) = exact_scene::parse_reorder_drop_payload(&value) else {
                self.at.refusal = Some("reorder drop payload is invalid or out of domain".into());
                return Verdict::AppRefused;
            };
            let runner = self.runner.as_mut().expect("reader target is live");
            return match runner.dispatch_native_reorder_drop(
                target.node,
                p.item_key,
                p.before_key,
                &p.from_list_id,
                &p.to_list_id,
            ) {
                Ok(Some(receipt)) => committed(&mut self.at.refusal, Ok(receipt)),
                Ok(None) => Verdict::Dropped,
                Err(e) => committed::<()>(&mut self.at.refusal, Err(e)),
            };
        }
        let parsed = match kind {
            NativeEvent::SwipeRight => value.is_empty().then_some(Raw::Swiperight),
            NativeEvent::SwipeLeft => value.is_empty().then_some(Raw::Swipeleft),
            NativeEvent::DetentRelease => Raw::detent_release_payload(&value),
            NativeEvent::HeightRelease => Raw::height_release_payload(&value),
            NativeEvent::TransformRelease => Raw::transform_release_payload(&value),
            NativeEvent::DoubleTap => value.is_empty().then_some(Raw::Dblclick),
            NativeEvent::LongPress => value.is_empty().then_some(Raw::LongPress),
            NativeEvent::PanRelease => Raw::pan_release_payload(&value),
            _ => None,
        };
        let Some(raw) = parsed else {
            self.at.refusal = Some("gesture commit payload is invalid or out of domain".into());
            return Verdict::AppRefused;
        };
        self.reader_event(target.node, raw)
    }

    fn reader_event(&mut self, node: u32, event: Raw) -> Verdict {
        let runner = self.runner.as_mut().expect("reader target is live");
        committed(&mut self.at.refusal, runner.dispatch(node, event))
    }
}

fn gesture_event_kind(kind: NativeEvent) -> EventKind {
    match kind {
        NativeEvent::SwipeRight => EventKind::Swiperight,
        NativeEvent::SwipeLeft => EventKind::Swipeleft,
        NativeEvent::DetentRelease => EventKind::Detentrelease,
        NativeEvent::HeightRelease => EventKind::Heightrelease,
        NativeEvent::TransformRelease => EventKind::Transformrelease,
        NativeEvent::DoubleTap => EventKind::Dblclick,
        NativeEvent::LongPress => EventKind::Longpress,
        NativeEvent::PanRelease => EventKind::Panrelease,
        NativeEvent::ReorderDrop => EventKind::Reorderdrop,
        _ => unreachable!("not a gesture commit event"),
    }
}

pub(super) fn reader(kind: NativeEvent) -> bool {
    matches!(
        kind,
        NativeEvent::Key
            | NativeEvent::HoverEnter
            | NativeEvent::HoverLeave
            | NativeEvent::SwipeRight
            | NativeEvent::SwipeLeft
            | NativeEvent::DetentRelease
            | NativeEvent::HeightRelease
            | NativeEvent::TransformRelease
            | NativeEvent::DoubleTap
            | NativeEvent::LongPress
            | NativeEvent::PanRelease
            | NativeEvent::ReorderDrop
    )
}

#[cfg(all(test, exact_native))]
mod gesture_commit_tests {
    use super::*;
    use exact_engine_api::{Engine, ShownInputs, Viewport};

    struct Fixed;
    impl Platform for Fixed {
        fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
            Metrics {
                width: 20.,
                height: size,
                baseline: size,
            }
        }
    }

    #[test]
    fn gesture_commit_intake_checks_selection_domain_and_stale_targets() {
        let src = r#"component App
  state count = 0
  state detent = 0
  action inc
    count = count + 1
  action snap(target: number, velocity: number)
    detent = target
  view
    column
      column gesture="swipe(both, knee=64)" swiperight=inc testId="card"
        text `Count ${count}`
      column gesture="detents(translate, -220, -110, 0)" detentrelease=snap testId="sheet"
        text `Detent ${detent}`
"#;
        let plan = contract::compile(src).expect("compile").encode();
        let vp = Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        };
        let mut engine = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
            &plan,
            1,
            Box::new(Fixed),
            vp,
            Links::ALL,
        )
        .expect("from_captured_plan");
        assert!(engine.open("/").is_ok());
        let rev = engine
            .take_revision()
            .expect("take_revision")
            .expect("initial revision");
        let revision = rev.header.revision;
        let mut snap = exact_scene::Snapshot::default();
        snap.apply(&rev).unwrap();
        let _ = engine.acknowledge(exact_engine_api::Acknowledgement::new(
            rev.header.session,
            revision,
            rev.header.generation,
        ));
        let identity = engine.shown_identity();

        let card = (1..=32u32)
            .find(|&id| {
                engine
                    .kernel()
                    .and_then(|k| k.node(id))
                    .and_then(|n| n.props.str(PropId::TestId))
                    == Some("card")
            })
            .expect("card node");
        let sheet = (1..=32u32)
            .find(|&id| {
                engine
                    .kernel()
                    .and_then(|k| k.node(id))
                    .and_then(|n| n.props.str(PropId::TestId))
                    == Some("sheet")
            })
            .expect("sheet node");
        let card_gen = snap.item(card).unwrap().node.generation;
        let sheet_gen = snap.item(sheet).unwrap().node.generation;

        // 1. Before install_gesture_receiver: per-kind selection is false even if hover is installed!
        engine.install_hover_receiver();
        assert!(!engine.native_reader_selected(NativeEvent::SwipeRight));
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                card_gen,
                Event::Native {
                    target: Target::new(revision, card, card_gen),
                    kind: NativeEvent::SwipeRight,
                    request: 0,
                    value: String::new(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::AppRefused);

        // 2. Install gesture receiver -> valid SwipeRight & DetentRelease run and update state!
        engine.install_gesture_receiver();
        assert!(engine.native_reader_selected(NativeEvent::SwipeRight));
        assert!(engine.native_reader_selected(NativeEvent::DetentRelease));

        // Non-empty swipe payload is refused at enqueue_input (pre-queue cap = 0).
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                card_gen,
                Event::Native {
                    target: Target::new(revision, card, card_gen),
                    kind: NativeEvent::SwipeRight,
                    request: 0,
                    value: "bad".into(),
                },
            ),
            Verdict::AppRefused
        );

        // Valid SwipeRight -> Accepted!
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                card_gen,
                Event::Native {
                    target: Target::new(revision, card, card_gen),
                    kind: NativeEvent::SwipeRight,
                    request: 0,
                    value: String::new(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);

        // Malformed DetentRelease -> AppRefused!
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                sheet_gen,
                Event::Native {
                    target: Target::new(revision, sheet, sheet_gen),
                    kind: NativeEvent::DetentRelease,
                    request: 0,
                    value: "NaN,0".into(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::AppRefused);

        // Valid DetentRelease -> Accepted!
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                sheet_gen,
                Event::Native {
                    target: Target::new(revision, sheet, sheet_gen),
                    kind: NativeEvent::DetentRelease,
                    request: 0,
                    value: "-220,-120.5".into(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);

        // Stale generation -> Dropped!
        assert_eq!(
            engine.post_shown(
                identity,
                revision,
                sheet_gen.wrapping_add(1),
                Event::Native {
                    target: Target::new(revision, sheet, sheet_gen.wrapping_add(1)),
                    kind: NativeEvent::DetentRelease,
                    request: 0,
                    value: "-110,0".into(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped);
    }

    #[test]
    fn reorder_drop_intake_validates_payload_single_and_cross_list_in_interim() {
        let src = r#"component App
  state left = ["a", "b", "c"]
  state right = ["d"]
  state solo = ["z"]
  state log = ""
  action onDrop(item: string, before: option<string>, ev: ReorderEvent)
    let b = match before { case some(v) => v, case none => "end" }
    log = `${item}->${b}:${ev.from}->${ev.to}`
  action onSolo(item: string, before: option<string>)
    let b = match before { case some(v) => v, case none => "end" }
    log = `solo:${item}->${b}`
  view
    column
      list id="left" testId="left" virtualized=true reorderGroup="board" reorderdrop=onDrop estimated-item-height=40 height=200
        for row in left key=row
          column height=40
            box reorderFor="left" width=24 height=24
            text row
      list id="right" testId="right" virtualized=true reorderGroup="board" reorderdrop=onDrop estimated-item-height=40 height=200
        for row in right key=row
          column height=40
            box reorderFor="right" width=24 height=24
            text row
      list id="solo" testId="solo" virtualized=true reorderdrop=onSolo estimated-item-height=40 height=120
        for row in solo key=row
          column height=40
            box reorderFor="solo" width=24 height=24
            text row
      text log testId="log"
"#;
        let plan = contract::compile(src).expect("compile").encode();
        let vp = Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        };
        let mut engine = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
            &plan,
            1,
            Box::new(Fixed),
            vp,
            Links::ALL,
        )
        .expect("from_captured_plan");
        assert!(engine.open("/").is_ok());
        let rev = engine.take_revision().expect("take").expect("rev");
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                1,
                rev.header.revision,
                rev.header.generation,
            )),
            Verdict::Accepted
        );
        assert!(rev.reorders.iter().any(|r| r.role == 0 && r.index == 3));
        assert!(rev.reorders.iter().any(|r| r.role == 1));
        assert!(rev.reorders.iter().any(|r| r.role == 2));

        let mut snap = exact_scene::Snapshot::default();
        snap.apply(&rev).unwrap();
        engine.install_gesture_receiver();
        let find =
            |e: &Interim<CapturedInputs<false, true>>, s: &exact_scene::Snapshot, tid: &str| {
                let id = (1..=64u32)
                    .find(|&id| {
                        e.kernel()
                            .and_then(|k| k.node(id))
                            .and_then(|n| n.props.str(PropId::TestId))
                            == Some(tid)
                    })
                    .expect(tid);
                Target::new(s.header.revision, id, s.item(id).unwrap().node.generation)
            };
        let post_drop =
            |e: &mut Interim<CapturedInputs<false, true>>, target: Target, value: &str| {
                let identity = e.shown_identity();
                e.post_shown(
                    identity,
                    target.revision,
                    target.generation,
                    Event::Native {
                        target,
                        kind: NativeEvent::ReorderDrop,
                        request: 0,
                        value: value.into(),
                    },
                )
            };
        let left = find(&engine, &snap, "left");
        let solo = find(&engine, &snap, "solo");

        // Oversized (>1024 B) & empty list id -> AppRefused pre-queue.
        let huge = format!(r#"["{}",null,"left","left"]"#, "x".repeat(1024));
        assert_eq!(post_drop(&mut engine, left, &huge), Verdict::AppRefused);
        assert_eq!(
            post_drop(&mut engine, left, r#"["a","b","","left"]"#),
            Verdict::AppRefused
        );
        // Cross-group mismatch ("left" -> "solo" which has no group) -> Dropped.
        assert_eq!(
            post_drop(&mut engine, solo, r#"["a",null,"left","solo"]"#),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped);
        // Valid single-list reorder: move "c" before "a".
        assert_eq!(
            post_drop(&mut engine, left, r#"["c","a","left","left"]"#),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev2 = engine.take_revision().unwrap().unwrap();
        engine.acknowledge(Acknowledgement::new(
            1,
            rev2.header.revision,
            rev2.header.generation,
        ));
        snap.apply(&rev2).unwrap();
        let log = find(&engine, &snap, "log");
        assert_eq!(
            snap.tables()
                .sides
                .texts
                .get(&u64::from(log.node))
                .map(|(_, s)| s.as_str()),
            Some("c->a:left->left")
        );

        // Valid cross-list move ("a" from "left" before "d" in "right").
        let right = find(&engine, &snap, "right");
        assert_eq!(
            post_drop(&mut engine, right, r#"["a","d","left","right"]"#),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev3 = engine.take_revision().unwrap().unwrap();
        engine.acknowledge(Acknowledgement::new(
            1,
            rev3.header.revision,
            rev3.header.generation,
        ));
        snap.apply(&rev3).unwrap();
        assert_eq!(
            snap.tables()
                .sides
                .texts
                .get(&u64::from(log.node))
                .map(|(_, s)| s.as_str()),
            Some("a->d:left->right")
        );
    }

    #[test]
    fn apple_gestures_reorder_tab_end_to_end() {
        let src = include_str!("../../../apps/apple-gestures/app.contract");
        let plan = contract::compile(src).expect("compile").encode();
        let vp = Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        };
        let mut engine = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
            &plan,
            1,
            Box::new(Fixed),
            vp,
            Links::ALL,
        )
        .expect("from_captured_plan");
        engine.install_gesture_receiver();
        assert!(engine.open("/").is_ok());
        let rev0 = engine.take_revision().expect("take").expect("rev0");
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                1,
                rev0.header.revision,
                rev0.header.generation,
            )),
            Verdict::Accepted
        );
        let mut snap = exact_scene::Snapshot::default();
        snap.apply(&rev0).unwrap();

        let find =
            |e: &Interim<CapturedInputs<false, true>>, s: &exact_scene::Snapshot, tid: &str| {
                let id = (1..=512u32)
                    .find(|&id| {
                        e.kernel()
                            .and_then(|k| k.node(id))
                            .and_then(|n| n.props.str(PropId::TestId))
                            == Some(tid)
                    })
                    .unwrap_or_else(|| panic!("missing testId {tid}"));
                Target::new(s.header.revision, id, s.item(id).unwrap().node.generation)
            };
        let tab_btn = find(&engine, &snap, "tab-reorder");
        let id0 = engine.shown_identity();
        assert_eq!(
            engine.post_shown(
                id0,
                tab_btn.revision,
                tab_btn.generation,
                Event::Press { node: tab_btn.node },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev1 = engine.take_revision().expect("take1").expect("rev1");
        engine.acknowledge(Acknowledgement::new(
            1,
            rev1.header.revision,
            rev1.header.generation,
        ));
        snap.apply(&rev1).unwrap();

        let reorders = &snap.tables().sides.reorders;
        assert!(reorders
            .values()
            .any(|(r, t)| r.role == 0 && t.starts_with("single-list")));
        assert!(reorders
            .values()
            .any(|(r, t)| r.role == 0 && t == "col-todoboard"));
        assert!(reorders
            .values()
            .any(|(r, t)| r.role == 0 && t == "col-doneboard"));
        assert!(reorders.values().any(|(r, t)| r.role == 1 && t == "t1"));
        assert!(reorders.values().any(|(r, _)| r.role == 2));

        let single = find(&engine, &snap, "single-list");
        let col_done = find(&engine, &snap, "col-done");
        let id1 = engine.shown_identity();
        assert_eq!(
            engine.post_shown(
                id1,
                single.revision,
                single.generation,
                Event::Native {
                    target: single,
                    kind: NativeEvent::ReorderDrop,
                    request: 0,
                    value: r#"["t1","t3","single-list","single-list"]"#.into(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev2 = engine.take_revision().expect("take2").expect("rev2");
        engine.acknowledge(Acknowledgement::new(
            1,
            rev2.header.revision,
            rev2.header.generation,
        ));
        snap.apply(&rev2).unwrap();
        let status = find(&engine, &snap, "reorder-status");
        assert_eq!(
            snap.tables()
                .sides
                .texts
                .get(&u64::from(status.node))
                .map(|(_, s)| s.as_str()),
            Some("Drops: 1 · t1->t3")
        );

        let id2 = engine.shown_identity();
        let col_done2 = find(&engine, &snap, "col-done");
        assert_eq!(
            engine.post_shown(
                id2,
                col_done2.revision,
                col_done2.generation,
                Event::Native {
                    target: col_done2,
                    kind: NativeEvent::ReorderDrop,
                    request: 0,
                    value: r#"["c1",null,"col-todo","col-done"]"#.into(),
                },
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let rev3 = engine.take_revision().expect("take3").expect("rev3");
        engine.acknowledge(Acknowledgement::new(
            1,
            rev3.header.revision,
            rev3.header.generation,
        ));
        snap.apply(&rev3).unwrap();
        let status3 = find(&engine, &snap, "reorder-status");
        assert_eq!(
            snap.tables()
                .sides
                .texts
                .get(&u64::from(status3.node))
                .map(|(_, s)| s.as_str()),
            Some("Drops: 2 · c1:col-todo->col-done@end")
        );
        let _ = col_done;
    }
}

fn field_policy<S: Answering>(
    runner: &Runner<S>,
    node: &NodeRef<'_>,
    submit: Option<field_submit::Receive<S>>,
) -> u32 {
    let Some((id, _)) = runner.site_of(node.id) else {
        return 0;
    };
    let plan = runner.plan();
    let site = plan.node(id);
    let value = site
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|binding| {
            binding.kind == BindingKind::Prop
                && PropId::from_wire(binding.id) == Some(PropId::Value)
        });
    let value = match value {
        None => 0,
        Some(binding) if exact_runner::vm::is_literal(plan, plan.code(binding.expr)) => {
            flag::FIELDLITERAL
        }
        Some(_) => flag::FIELDCOMPUTED,
    };
    let editable = match node.props.bool(PropId::Editable) {
        None => 0,
        Some(true) => flag::FIELDEDITABLE,
        Some(false) => flag::FIELDREADONLY,
    };
    site.handlers
        .iter()
        .fold(flag::FIELDPOLICY | value | editable, |flags, id| {
            flags
                | match plan.handler(id).event {
                    EventKind::Input => flag::FIELDINPUT,
                    EventKind::Change => flag::FIELDCHANGE,
                    EventKind::Focus => flag::FIELDFOCUS,
                    EventKind::Blur => flag::FIELDBLUR,
                    EventKind::Key => flag::FIELDKEY,
                    EventKind::Submit
                        if submit.is_some_and(|receive| {
                            receive(field_submit::Input::Advertise(node)) == Verdict::Accepted
                        }) =>
                    {
                        flag::FIELDSUBMIT
                    }
                    _ => 0,
                }
        })
}

fn check_key_bytes(kind: NativeEvent, len: usize) -> Result<(), &'static str> {
    if kind == NativeEvent::Key && len > MAX_NATIVE_KEY_BYTES {
        return Err("key input exceeds 256 UTF-8 bytes; send one keyboard record");
    }
    Ok(())
}

impl<S: Answering> Interim<S> {
    fn check_core_reader_target(&mut self, target: Target) -> Result<(), Verdict> {
        let shown = self.scene.snapshot();
        let node = shown.item(target.node).ok_or(Verdict::Dropped)?.node;
        if !checked!(
            self,
            ReaderRevision,
            target.revision != 0 && target.revision <= shown.header.revision
        ) || !checked!(self, ReaderGeneration, target.generation == node.generation)
            || !checked!(self, ReaderDisabled, node.flags & flag::DISABLED == 0)
            || !checked!(self, ReaderCovered, !shown.inert(target.node))
        {
            return Err(Verdict::Dropped);
        }
        let facts = self.at.scene_facts();
        let kernel = self.runner.as_ref().ok_or(Verdict::Dropped)?.kernel();
        let visits_match = shown.reader_visits_match(kernel, facts.visits, facts.presented);
        #[cfg(test)]
        let visits_match =
            visits_match && self.native_seed() != crate::native_tests::Seed::ReaderWalk;
        if visits_match {
            return Ok(());
        }
        let mut producer =
            exact_scene::Producer::new(self.scene.session(), 1).map_err(|_| Verdict::Dropped)?;
        #[cfg(test)]
        {
            self.input_slots.reader_fallback[0] += 1;
        }
        let tables = exact_scene::walk(kernel, &facts).map_err(|_| Verdict::Dropped)?;
        #[cfg(test)]
        {
            self.input_slots.reader_fallback[1] += 1;
        }
        let revision = producer
            .next(tables)
            .map_err(|_| Verdict::Dropped)?
            .ok_or(Verdict::Dropped)?;
        let mut current = exact_scene::Snapshot::default();
        current.apply(&revision).map_err(|_| Verdict::Dropped)?;
        if current.inert(target.node) {
            return Err(Verdict::Dropped);
        }
        Ok(())
    }
}
