use crate::harness::Fixed;
use exact_engine_api::{
    Acknowledgement, Answered, DialogAction, DialogCommand, DialogCommands, Engine, Event,
    Observation, Question, ShownIdentity, ShownInputs, Verdict,
};
use exact_engine_images::ImageScene;
use exact_engine_interim::{CapturedInputs, Interim, Linked, Links, DEFAULT_VIEWPORT, RECEIPTS};
use exact_scene::{NativeEvent, Observed, Phase, Target};

pub(super) const SESSION: u64 = 53;
pub(super) type Core = Interim<CapturedInputs<false, true>>;

#[derive(Clone, Copy, Debug)]
pub(super) enum Arrangement {
    Ordinary,
    Image,
}

pub(super) const ARRANGEMENTS: [Arrangement; 2] = [Arrangement::Ordinary, Arrangement::Image];

pub(super) fn core(plan: &[u8]) -> Result<Core, String> {
    core_with_selection::<false>(plan, true)
}

pub(super) fn session_engine(plan: &[u8]) -> Result<exact_core_engine::CoreEngine, String> {
    struct FixedPlatform;
    impl exact_scene::text::StyledPlatform for FixedPlatform {
        fn measure(
            &self,
            request: &exact_scene::text::Measurement<'_>,
        ) -> exact_engine_api::Metrics {
            let text: String = request.runs.iter().map(|r| r.text).collect();
            let size = request.runs.first().map_or(16., |r| r.style.font_size);
            let width = match request.width {
                exact_scene::text::AxisOffer::Definite(w) => w,
                exact_scene::text::AxisOffer::MinContent => 0.,
                exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
            };
            exact_engine_api::Platform::measure(&Fixed, &text, size, width)
        }
    }
    let decoded = exact_plan::Plan::decode(plan).map_err(|e| format!("{e:?}"))?;
    let mut engine = exact_core_engine::CoreEngine::new_origin(
        decoded,
        SESSION,
        exact_core_engine::HostInputs {
            viewport: exact_engine_api::DEFAULT_VIEWPORT,
            platform: Box::new(FixedPlatform),
            column: exact_core_plan::StyleColumn::Web,
        },
        false,
    )?;
    assert!(engine.select_dialog_commands()?);
    Ok(engine)
}

fn core_with_selection<const SCROLL: bool>(plan: &[u8], selected: bool) -> Result<Core, String> {
    let mut engine = Core::from_captured_plan::<SCROLL>(
        plan,
        SESSION,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Linked(Links::ALL, RECEIPTS),
    )?;
    assert_eq!(engine.select_dialog_commands()?, selected);
    Ok(engine)
}

pub(super) enum Publication {
    Ordinary(exact_scene::Snapshot),
    Image(ImageScene, exact_scene_images::Snapshot),
}

pub(super) struct Host {
    pub(super) engine: Core,
    pub(super) publication: Publication,
    shown_identity: Option<ShownIdentity>,
}

impl Host {
    pub(super) fn new(plan: &[u8], arrangement: Arrangement) -> Self {
        Self::with_selection(plan, arrangement, true)
    }

    pub(super) fn with_selection(plan: &[u8], arrangement: Arrangement, selected: bool) -> Self {
        Self::start::<false>(plan, arrangement, selected)
    }

    pub(super) fn with_scroll(plan: &[u8], arrangement: Arrangement) -> Self {
        Self::start::<true>(plan, arrangement, true)
    }

    fn start<const SCROLL: bool>(plan: &[u8], arrangement: Arrangement, selected: bool) -> Self {
        let mut engine = core_with_selection::<SCROLL>(plan, selected).unwrap();
        engine.open("/").unwrap();
        let publication = match arrangement {
            Arrangement::Ordinary => Publication::Ordinary(Default::default()),
            Arrangement::Image => {
                Publication::Image(ImageScene::new(SESSION).unwrap(), Default::default())
            }
        };
        let mut host = Self {
            engine,
            publication,
            shown_identity: None,
        };
        assert_eq!(host.publish(), Some(vec![]));
        host
    }

    pub(super) fn apply(&mut self) -> Option<Acknowledgement> {
        let (session, revision, generation) = match &mut self.publication {
            Publication::Ordinary(shown) => {
                let revision = self.engine.take_revision().unwrap()?;
                shown.apply(&revision).unwrap();
                let h = shown.header;
                (h.session, h.revision, h.generation)
            }
            Publication::Image(image, shown) => {
                let revision = image.take_with_access(&mut self.engine, None).unwrap()?;
                shown.apply(&revision).unwrap();
                let h = shown.header;
                (h.session, h.revision, h.generation)
            }
        };
        self.shown_identity = Some(self.engine.shown_identity());
        Some(Acknowledgement::new(session, revision, generation))
    }

    pub(super) fn acknowledge(
        &mut self,
        stamp: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        match &mut self.publication {
            Publication::Ordinary(_) => self.engine.acknowledge_dialogs(stamp),
            Publication::Image(image, _) => image.acknowledge_dialogs(&mut self.engine, stamp),
        }
    }

    pub(super) fn publish(&mut self) -> Option<Vec<DialogCommand>> {
        let stamp = self.apply()?;
        Some(self.acknowledge(stamp).unwrap())
    }

    pub(super) fn report_stack(&mut self, open: &[u32]) {
        match &mut self.publication {
            Publication::Ordinary(_) => self.engine.set_presented_dialogs(open),
            Publication::Image(image, _) => image.set_presented_dialogs(&mut self.engine, open),
        }
    }

    pub(super) fn node(&mut self, id: &str) -> u32 {
        let Ok(Answered::Node(Some(node))) =
            self.engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("missing control {id}")
        };
        node
    }

    pub(super) fn target(&mut self, id: &str) -> Target {
        let node = self.node(id);
        let (revision, generation) = match &self.publication {
            Publication::Ordinary(shown) => (
                shown.header.revision,
                shown.item(node).unwrap().node.generation,
            ),
            Publication::Image(_, shown) => (
                shown.header.revision,
                shown.item(node).unwrap().node.generation,
            ),
        };
        Target::new(revision, node, generation)
    }

    pub(super) fn generation(&self) -> u32 {
        match &self.publication {
            Publication::Ordinary(shown) => shown.header.generation,
            Publication::Image(_, shown) => shown.header.generation,
        }
    }

    pub(super) fn guarded_bit(&self) -> bool {
        match &self.publication {
            Publication::Ordinary(shown) => shown
                .entries()
                .iter()
                .find(|(_, url)| url == "/next")
                .unwrap()
                .0
                .back_guarded(),
            Publication::Image(_, shown) => shown
                .entries()
                .iter()
                .find(|(_, url)| url == "/next")
                .unwrap()
                .0
                .back_guarded(),
        }
    }

    fn park(engine: &mut Core, event: Event) -> Event {
        assert_eq!(engine.post(event), Verdict::Queued);
        engine.posted().pop_back().expect("reserved input")
    }

    pub(super) fn input(&mut self, event: Event) -> Verdict {
        let event = if matches!(self.publication, Publication::Image(..)) {
            Self::park(&mut self.engine, event)
        } else {
            event
        };
        assert_eq!(self.engine.post(event), Verdict::Queued);
        Engine::run(&mut self.engine)
    }

    pub(super) fn shown(&mut self, target: Target, event: Event) -> Verdict {
        self.shown_as(self.identity(), target, event)
    }

    pub(super) fn identity(&self) -> ShownIdentity {
        self.shown_identity
            .expect("the host has applied a revision")
    }

    pub(super) fn shown_as(
        &mut self,
        identity: ShownIdentity,
        target: Target,
        event: Event,
    ) -> Verdict {
        match &mut self.publication {
            Publication::Ordinary(_) => {
                assert_eq!(
                    self.engine
                        .post_shown(identity, target.revision, target.generation, event),
                    Verdict::Queued
                );
                Engine::run(&mut self.engine)
            }
            Publication::Image(image, _) => {
                // ImageSession parks the queue reservation for captured targets and dispatches
                // these through the companion. Its Pending::Engine branch uses Engine::run.
                let reservation = if matches!(event, Event::Native { .. }) {
                    Event::Press { node: target.node }
                } else {
                    event.clone()
                };
                Self::park(&mut self.engine, reservation);
                image.dispatch_shown(&mut self.engine, identity, target, event)
            }
        }
    }

    pub(super) fn press(&mut self, id: &str) -> Verdict {
        let target = self.target(id);
        self.shown(target, Event::Press { node: target.node })
    }

    pub(super) fn native(&mut self, id: &str, kind: NativeEvent) -> Verdict {
        let target = self.target(id);
        self.shown(
            target,
            Event::Native {
                target,
                kind,
                request: 0,
                value: String::new(),
            },
        )
    }

    pub(super) fn edit(&mut self, text: &str) -> Verdict {
        let target = self.target("field");
        self.shown(
            target,
            Event::Text {
                node: target.node,
                text: text.into(),
            },
        )
    }

    pub(super) fn observation(&mut self, interaction: u32) -> Event {
        let target = self.target("navigation");
        Event::Observed {
            record: Observation::new(
                SESSION,
                target.revision,
                self.generation(),
                target.node,
                target.generation,
                interaction,
                Observed::Navigation as u32,
                Phase::Completed as u32,
            ),
            value: Vec::new(),
        }
    }

    pub(super) fn expect_press(&mut self, id: &str) {
        assert_eq!(self.press(id), Verdict::Accepted, "press {id}");
    }

    pub(super) fn next_dirty(&mut self) {
        self.expect_press("push");
        assert_eq!(self.publish(), Some(vec![]));
        assert_eq!(self.edit("dirty"), Verdict::Accepted);
        assert_eq!(self.publish(), Some(vec![]));
    }

    pub(super) fn count(&self, name: &str) -> String {
        self.engine.state(&[name.into()]).unwrap().remove(0)
    }

    pub(super) fn command(&mut self, control: &str, action: DialogAction) -> u32 {
        self.expect_press(control);
        let target = self.node("confirm");
        let stamp = self.apply().expect("the command needs a revision");
        assert!(
            self.apply().is_none(),
            "the command waits for acknowledgement"
        );
        assert_eq!(
            self.acknowledge(stamp),
            Ok(vec![DialogCommand { target, action }])
        );
        assert_eq!(self.acknowledge(stamp), Ok(vec![]));
        assert!(self.apply().is_none());
        target
    }
}
