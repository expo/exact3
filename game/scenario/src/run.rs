use crate::report::{joined, JournalEntry, LineReport, PinEvidence, PinReport, Report, Status};
use crate::start::{Origin, Start, ViewStart};
use exact_game_core::{
    data, first_difference, Delivery, Entity, Game, Inbound, InputEvent, InputKind, Outbound,
    Player, PointerPhase, Policy, Registration, Sim, Tick, View,
};
use exact_game_render_core::Renderer;
use exact_game_replay::{first_divergence, replay_recording, Capsule, Recorder, Replay};

mod observe;
mod replay;
mod rollback;
mod types;

#[cfg(debug_assertions)]
pub use types::ScenarioFault;
pub use types::{
    Budget, BudgetKind, Condition, ConditionValue, Expect, JournalRange, Line, Look, LookTarget,
    Pin, RollbackInput, Step,
};

/// A frozen world start and the lines run against it.
pub struct Scenario {
    name: String,
    pub(crate) start: Option<Start>,
    pub(crate) lines: Vec<Line>,
    renderer: fn() -> Renderer,
    #[cfg(debug_assertions)]
    prove_scratch: bool,
    #[cfg(debug_assertions)]
    fault: Option<ScenarioFault>,
}
impl Scenario {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            start: None,
            lines: Vec::new(),
            renderer: || Renderer::new(Default::default(), 0, 1),
            #[cfg(debug_assertions)]
            prove_scratch: false,
            #[cfg(debug_assertions)]
            fault: None,
        }
    }
    pub fn new(name: &str, mut start: Start) -> Self {
        start.normalize();
        Self {
            start: Some(start),
            ..Self::named(name)
        }
    }
    /// Supplies the game's hostless render producers for look expectations.
    pub fn renderer(mut self, make: fn() -> Renderer) -> Self {
        self.renderer = make;
        self
    }
    /// Proves that kept scratch cannot change any tick's hash.
    #[cfg(debug_assertions)]
    pub fn prove_scratch(mut self) -> Self {
        self.prove_scratch = true;
        self
    }
    /// Injects one retained acceptance mutation.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn inject(mut self, fault: ScenarioFault) -> Self {
        self.fault = Some(fault);
        self
    }
    pub fn step(mut self, step: Step) -> Self {
        self.lines.push(Line::Step(step));
        self
    }
    pub fn expect(mut self, expect: Expect) -> Self {
        self.lines.push(Line::Expect(expect));
        self
    }
    pub fn line(mut self, line: Line) -> Self {
        self.lines.push(line);
        self
    }
    pub fn run<G: Game>(&self) -> Report {
        Runner::open::<G>(self)
            .map_or_else(|why| self.open_refused(why), |runner| runner.run::<G>(self))
    }
    fn open_refused(&self, why: String) -> Report {
        let mut report = Report::refused(&self.name, &why);
        report.refusal_details.push(why.clone());
        for (position, line) in self.lines.iter().enumerate() {
            report.push(LineReport::new(
                position + 1,
                line.text(),
                Status::Refused,
                &why,
            ));
        }
        report
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    tick: Tick,
    rows_written: u64,
    rows_propagated: u64,
    pages_copied: u64,
    bytes_uploaded: u64,
}

impl Sample {
    fn value(self, kind: BudgetKind) -> u64 {
        match kind {
            BudgetKind::RowsWritten => self.rows_written,
            BudgetKind::RowsPropagated => self.rows_propagated,
            BudgetKind::PagesCopied => self.pages_copied,
            BudgetKind::BytesUploaded => self.bytes_uploaded,
        }
    }
}

struct Runner {
    sim: Sim,
    source: exact_game_core::Content,
    reference: Option<Sim>,
    recorder: Option<Recorder>,
    registration: Registration,
    views: Vec<View>,
    specs: Vec<ViewStart>,
    settings: exact_game_core::Settings,
    renderer: Renderer,
    delivery: Delivery,
    cue_names: Vec<(u64, String)>,
    journal: Vec<JournalEntry>,
    journal_start: usize,
    samples: Vec<Sample>,
    #[cfg(debug_assertions)]
    fault: Option<ScenarioFault>,
}

impl Runner {
    fn open<G: Game>(scenario: &Scenario) -> Result<Self, String> {
        let start = scenario
            .start
            .as_ref()
            .ok_or_else(|| "scenario has no start; construct it with `Scenario::new`".to_owned())?;
        let source = exact_game_core::Content::default();
        let mut sim = match &start.origin {
            Origin::New {
                arguments,
                seed,
                identity,
            } => {
                let args = data::decode::<G::Args>(arguments)
                    .map_err(|error| format!("start arguments were refused: {error}"))?;
                Sim::new::<G>(args, *seed, *identity).map_err(|error| error.to_string())?
            }
            Origin::SaveWith { bytes, content } => {
                for bytes in content {
                    source.add(bytes.clone());
                }
                Sim::load_with::<G>(bytes, &source).map_err(|e| e.to_string())?
            }
            Origin::Save(bytes) => Sim::load::<G>(bytes).map_err(|error| error.to_string())?,
            Origin::Capsule {
                bytes,
                tick,
                identity,
            } => {
                let capsule = Capsule::decode(bytes).map_err(|error| error.to_string())?;
                let mut replay =
                    Replay::open::<G>(&capsule, *identity).map_err(|error| error.to_string())?;
                replay
                    .seek(Tick(*tick))
                    .map_err(|error| error.to_string())?;
                Sim::load::<G>(&replay.sim().save()).map_err(|error| error.to_string())?
            }
        };
        sim.hold_confirmation();
        let recorder = scenario
            .lines
            .iter()
            .any(|line| matches!(line, Line::Step(Step::RecordReplay)))
            .then(|| Recorder::start(&sim, 1))
            .transpose()
            .map_err(|error| format!("recording refused ({}): {error}", error.code()))?;
        let mut delivery = Delivery::new(sim.lifetime());
        let delivered = sim
            .deliver(&mut delivery, Policy::Live)
            .map_err(|error| error.to_string())?;
        let cue_names = G::registration()
            .lists()
            .iter()
            .flat_map(|list| list.cues)
            .map(|kind| (kind.id, kind.name.to_owned()))
            .collect::<Vec<_>>();
        let journal = delivered
            .into_iter()
            .map(|outbound| journal_entry(&cue_names, outbound))
            .collect::<Vec<_>>();
        let journal_start = journal.len();
        #[cfg(debug_assertions)]
        let recorder = if scenario.fault == Some(ScenarioFault::RecordAfterInitialDelivery) {
            recorder.map(|old| {
                drop(old);
                Recorder::start(&sim, 1).expect("the start it replaces was admitted")
            })
        } else {
            recorder
        };
        let views: Vec<View> = start.views.iter().map(ViewStart::make).collect();
        let renderer = (scenario.renderer)();
        Ok(Self {
            sim,
            source,
            reference: None,
            recorder,
            registration: G::registration(),
            views,
            specs: start.views.clone(),
            settings: {
                let settings: exact_game_core::Settings = start.settings.into();
                #[cfg(debug_assertions)]
                let settings = exact_game_core::Settings {
                    prove_scratch: scenario.prove_scratch,
                    ..settings
                };
                settings
            },
            renderer,
            delivery,
            cue_names,
            journal,
            journal_start,
            samples: Vec::new(),
            #[cfg(debug_assertions)]
            fault: scenario.fault,
        })
    }

    fn run<G: Game>(mut self, scenario: &Scenario) -> Report {
        let (mut refusals, views_valid) = self.preflight(scenario);
        if views_valid {
            self.refresh_picture();
            refusals.extend(self.camera_refusals(scenario));
        }
        if !refusals.is_empty() {
            let mut report = scenario.open_refused(format!(
                "preflight found {} refusal(s); correct every listed line",
                refusals.len()
            ));
            report.refusal_details = refusals;
            report.opened_at = self.sim.tick();
            report.stopped_at = self.sim.tick();
            report.stopping_save = self.sim.save();
            report.journal = self.journal.clone();
            return report;
        }
        let mut report = Report::opened(&scenario.name);
        report.opened_at = self.sim.tick();
        let mut stopped = None;
        for (index, line) in scenario.lines.iter().enumerate() {
            let position = index + 1;
            if let Some(at) = stopped {
                report.push(LineReport::new(
                    position,
                    line.text(),
                    Status::Refused,
                    format!("not run after line {at} failed"),
                ));
                continue;
            }
            let (status, seen) = match line {
                Line::Step(step) => self.drive::<G>(step),
                Line::Expect(expect) => self.observe::<G>(expect, position, &mut report),
            };
            if matches!(status, Status::Failed | Status::Refused) {
                stopped = Some(position);
            }
            report.push(LineReport::new(position, line.text(), status, seen));
        }
        report.stopped_at = self.sim.tick();
        report.stopping_save = self.sim.save();
        report.journal = self.journal;
        report
    }

    fn preflight(&self, scenario: &Scenario) -> (Vec<String>, bool) {
        let start = scenario.start.as_ref().expect("opened start");
        let mut out = Vec::new();
        let mut views_valid = true;
        for (index, (spec, view)) in self.specs.iter().zip(&self.views).enumerate() {
            let pixels = view.size_pixels();
            let size_valid = spec
                .size
                .into_iter()
                .all(|value| value.is_finite() && value >= 0.0);
            let scale_valid = spec.scale.is_finite() && spec.scale > 0.0;
            let insets_valid = spec
                .safe_area
                .into_iter()
                .all(|value| value.is_finite() && value >= 0.0);
            if !size_valid || !scale_valid || !insets_valid {
                out.push(format!(
                    "start view {} has invalid dimensions; give it finite positive size and scale and finite non-negative safe insets",
                    spec.id
                ));
                views_valid = false;
            } else if pixels[0] == 0 || pixels[1] == 0 {
                out.push(format!(
                    "start view {} is {}x{} pixels (zero pixels); increase its size or scale",
                    spec.id, pixels[0], pixels[1]
                ));
                views_valid = false;
            }
            if self.specs[..index]
                .iter()
                .any(|earlier| earlier.id == spec.id)
            {
                out.push(format!(
                    "start view {} appears more than once; give every view a distinct id",
                    spec.id
                ));
            }
        }
        for (index, line) in scenario.lines.iter().enumerate() {
            let position = index + 1;
            if let Line::Step(step) = line {
                if let Some((player, action)) = step.action() {
                    let bound = start
                        .players
                        .iter()
                        .any(|known| known.player == player && known.has(action));
                    if !bound {
                        out.push(format!(
                            "line {position}: p{} action `{action}` has no binding; add it to the start's player",
                            player.0
                        ));
                    }
                }
                if let Step::Pointer { view, point, .. } = step {
                    let spec = self.specs.iter().find(|known| known.id == *view);
                    if spec.is_none() {
                        out.push(format!(
                            "line {position}: view {view} is absent; add it to the start"
                        ));
                    } else if !point.iter().all(|value| value.is_finite()) {
                        out.push(format!(
                            "line {position}: pointer coordinate is not finite; give a finite point in view {view}"
                        ));
                    } else if spec.is_some_and(|spec| {
                        point[0] < 0.0
                            || point[1] < 0.0
                            || point[0] >= spec.size[0]
                            || point[1] >= spec.size[1]
                    }) {
                        out.push(format!(
                            "line {position}: pointer {},{} is outside view {view}; give a point from 0 up to its width and height",
                            point[0], point[1]
                        ));
                    }
                }
                if matches!(step, Step::Wait { at_most: 0, .. }) {
                    out.push(format!(
                        "line {position}: a wait waits zero ticks; give it at least one tick"
                    ));
                }
            }
            if let Line::Expect(Expect::Look(look)) = line {
                if self.view_index(look.view).is_none() {
                    out.push(format!(
                        "line {position}: view {} is absent; add it to the start",
                        look.view
                    ));
                }
            }
        }
        (out, views_valid)
    }

    fn camera_refusals(&self, scenario: &Scenario) -> Vec<String> {
        let mut out = Vec::new();
        for (index, line) in scenario.lines.iter().enumerate() {
            let Line::Expect(Expect::Look(look)) = line else {
                continue;
            };
            let Some(view) = self.view_index(look.view) else {
                continue;
            };
            if self.views[view].camera().is_none() {
                out.push(format!(
                    "line {}: view {} has no camera; set one in `Game::view`",
                    index + 1,
                    look.view
                ));
            }
        }
        out
    }

    fn refresh_picture(&mut self) {
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        self.renderer
            .advance(&mut self.sim, &mut views, 0, &self.settings);
    }

    fn drive<G: Game>(&mut self, step: &Step) -> (Status, String) {
        self.journal_start = self.journal.len();
        self.samples.clear();
        let before = self.sim.tick();
        if matches!(step, Step::SaveLoad) {
            return match self.save_load::<G>() {
                Ok(bytes) => (
                    Status::Passed,
                    format!("loaded {bytes} save bytes at tick {}", self.sim.tick().0),
                ),
                Err(error) => (Status::Failed, error),
            };
        }
        if matches!(step, Step::RecordReplay) {
            return match self.record_replay::<G>() {
                Ok(bytes) => (
                    Status::Passed,
                    format!("capsule {bytes} bytes; no divergence; messages and cues agree"),
                ),
                Err(error) => (Status::Failed, error),
            };
        }
        let result = match step {
            Step::Press { player, action } => self
                .action(*player, action, true)
                .and_then(|_| self.action(*player, action, false))
                .and_then(|_| self.ticks(1, true).map(|_| ())),
            Step::Release { player, action } => self
                .action(*player, action, false)
                .and_then(|_| self.ticks(1, true).map(|_| ())),
            Step::Hold {
                player,
                action,
                ticks,
            } => self
                .action(*player, action, true)
                .and_then(|_| self.ticks(*ticks, true).map(|_| ()))
                .and_then(|_| self.action(*player, action, false)),
            Step::Pointer {
                player,
                view,
                phase,
                point,
            } => self.pointer(*player, *view, *phase, *point),
            Step::Message {
                player,
                topic,
                payload,
            } => self
                .input(
                    *player,
                    InputKind::Message(Inbound {
                        topic: topic.clone(),
                        payload: payload.clone(),
                    }),
                )
                .and_then(|_| self.ticks(1, true).map(|_| ())),
            Step::Axis {
                player,
                name,
                value,
            } => self
                .input(*player, InputKind::Axis(name.clone(), *value))
                .and_then(|_| self.ticks(1, true).map(|_| ())),
            Step::Advance(ticks) => self.ticks(*ticks, true).map(|_| ()),
            Step::Wait { condition, at_most } => return self.wait(condition, *at_most),
            Step::CheckpointRestore { ticks } => self.rollback(*ticks, &[]),
            Step::Rollback { ticks, inputs } => self.rollback(*ticks, inputs),
            Step::SaveLoad | Step::RecordReplay => unreachable!("handled above"),
        };
        let collected = self.collect();
        match result {
            Ok(()) if collected.is_ok() => (
                Status::Passed,
                format!("tick {} -> {}", before.0, self.sim.tick().0),
            ),
            Ok(()) => (Status::Failed, collected.unwrap_err()),
            Err(error) => (Status::Failed, error),
        }
    }

    fn wait(&mut self, condition: &Condition, at_most: u64) -> (Status, String) {
        let mut elapsed = 0;
        loop {
            let value = condition.evaluate(&self.sim.world());
            #[cfg(debug_assertions)]
            let value = if self.fault == Some(ScenarioFault::IgnoreLoadedWaitOutcome)
                && self.reference.is_some()
            {
                ConditionValue::new(false, value.seen)
            } else {
                value
            };
            if value.holds {
                let _ = self.collect();
                return (
                    Status::Passed,
                    format!(
                        "held at tick {} after {elapsed} ticks: {}",
                        self.sim.tick().0,
                        value.seen
                    ),
                );
            }
            if elapsed == at_most {
                let _ = self.collect();
                return (
                    Status::Failed,
                    format!(
                        "last saw `{}` at tick {}; gave up at tick {}",
                        value.seen,
                        self.sim.tick().0,
                        self.sim.tick().0
                    ),
                );
            }
            match self.ticks(1, true) {
                Ok(ran) => elapsed += ran,
                Err(error) => {
                    let _ = self.collect();
                    return (
                        Status::Failed,
                        format!("{error}; wait stopped after {elapsed} ticks"),
                    );
                }
            }
        }
    }
    fn save_load<G: Game>(&mut self) -> Result<usize, String> {
        self.collect()?;
        let save = self.sim.save();
        let mut loaded =
            Sim::load_with::<G>(&save, &self.source).map_err(|error| error.to_string())?;
        loaded.hold_confirmation();
        let difference =
            first_difference(&save, &loaded.save()).map_err(|error| error.to_string())?;
        if let Some(difference) = difference {
            return Err(format!(
                "save/load diverged at tick {}: first difference: {}",
                loaded.tick().0,
                difference.describe(&self.registration)
            ));
        }
        let kept: Vec<_> = self.views.iter().map(View::keep).collect();
        let previous = std::mem::replace(&mut self.sim, loaded);
        let mut views: Vec<View> = self.specs.iter().map(ViewStart::make).collect();
        for ((view, kept), old) in views.iter_mut().zip(kept).zip(&self.views) {
            if view.id() != old.id() {
                return Err("view transfer changed a view id".into());
            }
            #[cfg(debug_assertions)]
            if self.fault == Some(ScenarioFault::DropKeptView) {
                continue;
            }
            let kept = kept.transfer(&previous, &self.sim).map_err(str::to_owned)?;
            view.put_back(&self.sim, kept).map_err(str::to_owned)?;
        }
        self.views = views;
        #[cfg(debug_assertions)]
        let replace_original = self.fault == Some(ScenarioFault::AdvanceReplacementOnSecondLoad)
            && self.reference.is_some();
        #[cfg(not(debug_assertions))]
        let replace_original = false;
        if self.reference.is_none() || replace_original {
            self.reference = Some(previous);
        }
        #[cfg(debug_assertions)]
        if replace_original {
            self.reference.as_mut().unwrap().step(1);
        }
        self.delivery = Delivery::new(self.sim.lifetime());
        let _ = self
            .sim
            .deliver(&mut self.delivery, Policy::Live)
            .map_err(|error| error.to_string())?;
        self.refresh_picture();
        Ok(save.len())
    }
    fn action(&mut self, player: Player, action: &str, down: bool) -> Result<(), String> {
        let kind = if down {
            InputKind::Pressed(action.to_owned())
        } else {
            InputKind::Released(action.to_owned())
        };
        self.input(player, kind)
    }

    fn pointer(
        &mut self,
        player: Player,
        view: u32,
        phase: PointerPhase,
        point: [f32; 2],
    ) -> Result<(), String> {
        let spec = self
            .specs
            .iter()
            .find(|known| known.id == view)
            .ok_or_else(|| format!("view {view} is absent"))?;
        self.input(player, InputKind::Pointer(spec.pointer(phase, point)))?;
        self.ticks(1, true).map(|_| ())
    }
    fn input(&mut self, player: Player, kind: InputKind) -> Result<(), String> {
        let event = InputEvent {
            at: self.sim.tick(),
            player,
            kind,
        };
        self.sim
            .input(event.clone())
            .map_err(|error| error.to_string())?;
        if let Some(reference) = &mut self.reference {
            reference.input(event).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    fn ticks(&mut self, ticks: u64, committed: bool) -> Result<u64, String> {
        let mut ran = 0;
        for _ in 0..ticks {
            ran += self.advance_one(committed, committed)?;
        }
        Ok(ran)
    }
    fn advance_one(&mut self, committed: bool, follow_reference: bool) -> Result<u64, String> {
        self.sim.reset_counters();
        let uploaded_before = self.renderer.counters().bytes_uploaded;
        let tick_before = self.sim.tick();
        let advance = 1;
        #[cfg(debug_assertions)]
        let advance = if self.settings.prove_scratch {
            self.sim
                .prove_scratch(1)
                .map_err(|error| error.to_string())?;
            0
        } else {
            advance
        };
        let mut views: Vec<&mut View> = self.views.iter_mut().collect();
        self.renderer
            .advance(&mut self.sim, &mut views, advance, &self.settings);
        let tick_after = self.sim.tick();
        let advanced = tick_after.0.saturating_sub(tick_before.0);
        if advanced == 0 {
            return Err(if self.sim.is_paused() {
                #[cfg(debug_assertions)]
                if self.fault == Some(ScenarioFault::VaguePauseRefusal) {
                    return Err("world is paused".into());
                }
                format!(
                    "world is paused at tick {}; resume it by setting the game's declared pause argument to false before advancing",
                    tick_after.0
                )
            } else {
                format!(
                    "world did not advance from tick {}; correct the game clock before advancing",
                    tick_before.0
                )
            });
        }
        if follow_reference {
            if let Some(reference) = &mut self.reference {
                reference.step(1);
            }
        }
        if committed {
            let through = Tick(tick_after.0 - 1);
            self.sim.confirm(through).map_err(|e| e.to_string())?;
            if let Some(reference) = &mut self.reference {
                reference.confirm(through).map_err(|e| e.to_string())?;
            }
        }
        if follow_reference {
            if let Some(reference) = &self.reference {
                if self.sim.hash() != reference.hash()
                    || self.sim.emitted_digest() != reference.emitted_digest()
                {
                    let difference = first_difference(&reference.save(), &self.sim.save())
                        .map_err(|error| error.to_string())?
                        .map(|difference| difference.describe(&self.registration))
                        .unwrap_or_else(|| "emitted output differs".to_owned());
                    return Err(format!(
                        "save/load diverged at tick {}: first difference: {difference}",
                        tick_after.0
                    ));
                }
            }
        }
        if committed {
            if let Some(recorder) = &mut self.recorder {
                #[cfg(debug_assertions)]
                let recorded = if self.fault == Some(ScenarioFault::ObserveLoadedHistory) {
                    &self.sim
                } else {
                    self.reference.as_ref().unwrap_or(&self.sim)
                };
                #[cfg(not(debug_assertions))]
                let recorded = self.reference.as_ref().unwrap_or(&self.sim);
                recorder
                    .observe(recorded)
                    .map_err(|error| error.to_string())?;
            }
        }
        let counters = self.sim.counters();
        self.samples.push(Sample {
            tick: self.sim.tick(),
            rows_written: counters.rows_written(),
            rows_propagated: counters.rows_propagated(),
            pages_copied: counters.pages_copied(),
            bytes_uploaded: self.renderer.counters().bytes_uploaded - uploaded_before,
        });
        Ok(advanced)
    }

    fn collect(&mut self) -> Result<(), String> {
        for outbound in self
            .sim
            .deliver(&mut self.delivery, Policy::Live)
            .map_err(|error| error.to_string())?
        {
            self.journal.push(journal_entry(&self.cue_names, outbound));
        }
        Ok(())
    }

    fn view_index(&self, id: u32) -> Option<usize> {
        self.specs.iter().position(|view| view.id == id)
    }
}

fn journal_entry(cue_names: &[(u64, String)], outbound: Outbound) -> JournalEntry {
    match outbound {
        Outbound::Message(message) => JournalEntry::message(message),
        Outbound::Cue(cue) => {
            let name = cue_names
                .iter()
                .find(|(id, _)| *id == cue.key.kind)
                .map_or_else(
                    || format!("{:#018x}", cue.key.kind),
                    |(_, name)| name.clone(),
                );
            JournalEntry::cue(name, cue, false)
        }
        Outbound::Replayed(cue) => {
            let name = cue_names
                .iter()
                .find(|(id, _)| *id == cue.key.kind)
                .map_or_else(
                    || format!("{:#018x}", cue.key.kind),
                    |(_, name)| name.clone(),
                );
            JournalEntry::cue(name, cue, true)
        }
    }
}
