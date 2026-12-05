//! Host-facing adapter hooks on [`CoreEngine`] for development tooling, image
//! publication, style inspection, captured/shown inputs, and session replay.
//!
//! Strictly gated behind `#[cfg(feature = "std")]` so `#![no_std]` + `alloc`
//! device release builds (`--no-default-features`) link zero bytes of this module (P9).

use super::*;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Default host viewport matching the development and mobile simulator baseline.
pub const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 16.,
};

/// Plain [`Platform`] adapter implementing [`StyledPlatform`] by flattening runs
/// to the first run's font size.
pub struct PlainPlatform(pub Box<dyn Platform>);

impl StyledPlatform for PlainPlatform {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|run| run.text.as_ref()).collect();
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let font_size = request.runs.first().map_or(16., |r| r.style.font_size);
        self.0.measure(&text, font_size, width)
    }
}

/// Deterministic monospace [`StyledPlatform`] for hostless sessions, verifiers, and tests.
pub struct MonospacePlatform;

impl StyledPlatform for MonospacePlatform {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = request.runs.first().map_or(16., |r| r.style.font_size);
        let char_w = size * 0.6;
        let line_h = size * 1.25;
        let max_w = match request.width {
            AxisOffer::Definite(w) => w.max(0.),
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        if text.is_empty() {
            return Metrics {
                width: 0.,
                height: line_h,
                baseline: size,
            };
        }
        let mut lines = 1usize;
        let mut max_line_w = 0f32;
        for raw_line in text.split('\n') {
            if lines > 1 {
                // newline already counted below
            }
            let w = raw_line.chars().count() as f32 * char_w;
            if max_w.is_finite() && max_w > 0. && w > max_w {
                let per_line = (max_w / char_w).floor().max(1.) as usize;
                let count = raw_line.chars().count();
                let wrapped = count.div_ceil(per_line).max(1);
                lines += wrapped - 1;
                max_line_w = max_line_w.max(max_w.min(w));
            } else {
                max_line_w = max_line_w.max(w);
            }
        }
        lines += text.matches('\n').count();
        Metrics {
            width: max_line_w,
            height: line_h * lines as f32,
            baseline: size,
        }
    }
}

/// Build [`HostInputs`] from a plain [`Platform`] callback.
pub fn plain_host(
    viewport: Viewport,
    measure: Box<dyn Platform>,
    column: exact_style_api::metrics::Column,
) -> HostInputs {
    HostInputs {
        viewport,
        platform: Box::new(PlainPlatform(measure)),
        column,
    }
}

/// Build [`HostInputs`] with deterministic monospace text metrics on the `Web` column.
pub fn monospace_host(viewport: Viewport) -> HostInputs {
    HostInputs {
        viewport,
        platform: Box::new(MonospacePlatform),
        column: exact_style_api::metrics::Column::Web,
    }
}

/// Optional development metadata attached by `session/` or `apple/development/`.
#[derive(Clone, Debug, Default)]
pub struct DevState {
    pub app_dir: Option<PathBuf>,
    pub files: Vec<String>,
    pub sites: BTreeMap<u32, Site>,
    pub tokens: BTreeMap<String, String>,
    pub selection_table: Option<Vec<u8>>,
}

/// Node style metadata returned to `exact-style` for `StyleRead` trace construction.
#[derive(Clone, Debug)]
pub struct StyleNodeInfo {
    pub node: Node,
    pub declaration: Option<u32>,
    pub parent: Option<Node>,
    pub is_dark: bool,
    pub token_name: Option<String>,
}

/// Hostless shown-input state for `not(exact_native)` `std` builds.
#[cfg(not(exact_native))]
#[derive(Default)]
pub(crate) struct ShownReceiver {
    pub epoch: reply_authority::ReplyEpoch,
    pub captured: bool,
}

impl CoreEngine {
    /// Construct from encoded plan bytes using dynamic links.
    pub fn from_plan_bytes(bytes: &[u8], id: u64, host: HostInputs) -> Result<Self, String> {
        let plan = Plan::decode_linked(bytes, None).map_err(|e| e.to_string())?;
        Self::new(plan, id, host)
    }

    /// Construct from encoded plan bytes using explicit generated links.
    pub fn from_plan_bytes_selected(
        bytes: &[u8],
        id: u64,
        host: HostInputs,
        links: Links,
    ) -> Result<Self, String> {
        let plan = Plan::decode_linked(bytes, None).map_err(|e| e.to_string())?;
        Self::selected(plan, id, host, links)
    }

    /// List the app-call source names declared in encoded plan bytes.
    pub fn app_sources(bytes: &[u8]) -> Result<Vec<String>, String> {
        let plan = Plan::decode_linked(bytes, None).map_err(|e| e.to_string())?;
        Ok(Self::plan_app_sources(&plan))
    }

    /// List the app-call source names declared in a decoded [`Plan`].
    pub fn plan_app_sources(plan: &Plan) -> Vec<String> {
        plan.sources
            .iter()
            .map(|s| plan.str(s.name))
            .filter(|n| {
                plan.fetch_named(n).is_none()
                    && plan.module_named(n).is_none()
                    && !exact_plan::runner_owned_source(n)
            })
            .map(String::from)
            .collect()
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Borrow the loaded [`Plan`].
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Whether `open` has booted a session.
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// Current viewport in logical points and body font size.
    pub fn viewport(&self) -> Viewport {
        self.host_viewport
    }

    /// Current scene document generation.
    pub fn scene_generation(&self) -> u32 {
        self.generation
    }

    /// Select a construction-scoped scene generation before the first publication.
    pub fn set_scene_generation(&mut self, generation: u32) -> Result<(), String> {
        if self.scene.snapshot().header.revision != 0 {
            return Err("select a scene generation before the first publication".into());
        }
        self.generation = generation;
        let session_id = self.scene.session();
        let scene = Scene::new(session_id, generation)?;
        #[cfg(not(exact_native))]
        let scene = match EDITS || ROUTES {
            true => scene.fold_behind(),
            false => scene,
        };
        self.scene = scene;
        Ok(())
    }

    /// Clone of the currently presented scene [`exact_scene::Snapshot`].
    pub fn snapshot(&self) -> exact_scene::Snapshot {
        self.scene.snapshot().clone()
    }

    /// Project the live scene to [`exact_scene::Tables`] without advancing revisions.
    pub fn resolved_tables(&self) -> Result<Option<exact_scene::Tables>, String> {
        let Some(session) = self.session.as_ref() else {
            return Ok(None);
        };
        let mut numbers = self.numbers.clone();
        let projection =
            self.sites
                .project::<EDITS>(&session.style_reader(), &self.entries, &mut numbers)?;
        Ok(Some(projection.tables))
    }

    /// Active screen's text in reading order, for development sessions.
    pub fn screen(&self) -> Result<Vec<String>, String> {
        let tables = self
            .resolved_tables()?
            .ok_or("open the app before reading the screen")?;
        let mut producer = exact_scene::Producer::new(1, 1)?;
        producer.walked(tables)?;
        let scene = producer.snapshot();
        Ok(scene
            .reading_order()
            .into_iter()
            .filter_map(|node| {
                scene
                    .row::<exact_scene::Text>(node)
                    .map(|(_, text)| text.clone())
            })
            .collect())
    }

    /// Read a declared root state slot value by authored name.
    pub fn slot_value(&self, path: &str) -> Result<&exact_plan::Value, String> {
        let session = self
            .session
            .as_ref()
            .ok_or("open the app before reading its state")?;
        let id = (0..self.plan.slots.len())
            .map(|i| exact_plan::SlotsId(i as u32))
            .find(|&id| self.plan.str(self.plan.slot(id).name) == path)
            .ok_or_else(|| {
                format!("state `{path}` is not declared by the running app; reopen it")
            })?;
        session
            .slot(id)
            .ok_or_else(|| format!("state `{path}` is screen-local and not a root slot"))
    }

    /// Dialog IDs currently opened via `showModal(...)`.
    pub fn open_modals(&self) -> Vec<String> {
        self.session
            .as_ref()
            .and_then(|s| s.open_modals())
            .map(|m| m.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Live scrollable node IDs in the currently projected scene.
    pub fn scrollable(&self) -> Vec<Node> {
        let Ok(Some(tables)) = self.resolved_tables() else {
            return Vec::new();
        };
        tables
            .items
            .iter()
            .filter(|item| item.node.flags & exact_scene::flag::SCROLLS != 0)
            .map(|item| item.node.node)
            .collect()
    }

    /// Declaration index in `plan.nodes` that produced `node`, if mounted.
    pub fn site_of(&self, node: Node) -> Option<u32> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        self.sites
            .site(session.core(), id)
            .map(|(_, site)| site.declaration)
    }

    /// Mark publication dirty so the next `take_revision` emits a fresh revision.
    pub fn mark_dirty(&mut self) {
        self.publication.changed(false);
    }

    /// Execute an action directly on the booted session and mark publication dirty.
    pub fn run_action(
        &mut self,
        action: exact_plan::ActionsId,
        params: &[exact_plan::Value],
    ) -> Result<(), String> {
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| "open the app before running an action".to_string())?;
        session
            .action(action, params)
            .map_err(|e| format!("action {action:?}: {e:?}"))?;
        self.publication.changed(false);
        Ok(())
    }

    /// Resolve the action handler registered on `node` for `kind`, if mounted.
    pub fn node_handler(
        &self,
        node: Node,
        kind: exact_plan::EventKind,
    ) -> Option<exact_plan::ActionsId> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        session.handler(id, kind)
    }

    /// The engine's session identifier.
    pub fn session_id(&self) -> u64 {
        self.scene.session()
    }

    /// Record a decoded image's intrinsic pixel dimensions for `node`.
    pub fn set_intrinsic_size(&mut self, node: Node, width: f32, height: f32) -> Verdict {
        if !width.is_finite() || !height.is_finite() || width < 0. || height < 0. {
            return Verdict::AppRefused;
        }
        if self.session.is_none() {
            return Verdict::Ended;
        }
        let changed = self.intrinsic_sizes.insert(node, (width, height)) != Some((width, height));
        if changed {
            self.publication.changed(false);
        }
        Verdict::Accepted
    }

    /// Previously reported intrinsic size for `node`, if any.
    pub fn intrinsic_size(&self, node: Node) -> Option<(f32, f32)> {
        self.intrinsic_sizes.get(&node).copied()
    }

    /// Revision and turn counters used by `ImageScene` report shortcuts.
    pub fn image_publication_inputs(&self) -> (u64, u64) {
        (self.scene.snapshot().header.revision, self.recorded())
    }

    /// Dispatch a development carrier's text input by `test_id`, returning `Ok(Some(secure))`
    /// if an eligible field accepted the input, `Ok(None)` if no eligible field matched, or
    /// `Err(verdict)` if the engine refused it.
    pub fn type_from_host(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        self.drain();
        let Ok(Answered::Node(Some(node))) = self.sync(Question::Find {
            test_id: test_id.into(),
        }) else {
            return Ok(None);
        };
        let is_field = self.session.as_ref().is_some_and(|session| {
            self.numbers
                .resolve(&session.reader(), node)
                .and_then(|id| self.sites.site(session.core(), id))
                .is_some_and(|(kind, _)| kind == Kind::Field)
        });
        if !is_field {
            return Ok(None);
        }
        let event = Event::Text { node, text };
        let secure = self.secure(&event);
        let queued = self.post(event);
        let verdict = if queued == Verdict::Queued {
            self.run()
        } else {
            queued
        };
        if verdict == Verdict::Accepted {
            Ok(Some(secure))
        } else {
            Err(verdict)
        }
    }

    /// Replay a journaled event during session restore.
    pub fn replay_journal_event(
        &mut self,
        event: Event,
        _arrival: Option<Arrival>,
        _admitted_observation: bool,
    ) -> Verdict {
        let queued = self.post(event);
        if queued == Verdict::Queued {
            self.run()
        } else {
            queued
        }
    }

    /// Replay a captured clock firing during session restore.
    pub fn replay_clock_step(&mut self, firing: &ClockFiring) -> Verdict {
        let by_ms = firing.now_ms;
        let queued = self.post(Event::Clock { by_ms: Some(by_ms) });
        if queued == Verdict::Queued {
            self.run()
        } else {
            queued
        }
    }

    /// Finalize journal replay before admitting live input.
    pub fn finish_journal_replay(&mut self) -> bool {
        self.drain();
        true
    }

    /// Deliver a reply while invoking `admitted` before mutating session state if the
    /// capability is currently outstanding.
    pub fn deliver_recorded(
        &mut self,
        capability: &Capability,
        reply: Reply,
        admitted: impl FnOnce(&Reply),
    ) -> Result<Verdict, Verdict> {
        admitted(&reply);
        let verdict = self.deliver(capability, reply);
        if matches!(
            verdict,
            Verdict::WrongSession
                | Verdict::StaleGeneration
                | Verdict::Consumed
                | Verdict::Cancelled
                | Verdict::Ended
        ) {
            Err(verdict)
        } else {
            Ok(verdict)
        }
    }

    /// Attach optional development source map and token overrides.
    pub fn attach_development(&mut self, dev: DevState) {
        self.dev = Some(Box::new(dev));
    }

    /// Borrow attached development state, if any.
    pub fn dev_state(&self) -> Option<&DevState> {
        self.dev.as_deref()
    }

    /// Mutably borrow attached development state, if any.
    pub fn dev_state_mut(&mut self) -> Option<&mut DevState> {
        self.dev.as_deref_mut()
    }

    /// Read node style metadata for `exact-style` trace resolution.
    pub fn style_node_info(&self, node: Node) -> Result<StyleNodeInfo, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "open the app before reading style traces".to_string())?;
        let reader = session.reader();
        let id = self
            .numbers
            .resolve(&reader, node)
            .ok_or_else(|| format!("no node {node} is mounted"))?;
        let declaration = self
            .sites
            .site(session.core(), id)
            .map(|(_, site)| site.declaration);
        let parent = reader
            .ancestor(id, |pid| pid != id)
            .and_then(|pid| self.numbers.held(pid));
        Ok(StyleNodeInfo {
            node,
            declaration,
            parent,
            is_dark: false,
            token_name: None,
        })
    }

    pub(crate) fn sync_dev(&mut self, question: Question) -> Result<Answered, Verdict> {
        match question {
            Question::Sources => {
                let files = self
                    .dev
                    .as_ref()
                    .map(|d| d.files.clone())
                    .unwrap_or_default();
                Ok(Answered::Texts(files))
            }
            Question::Site { node } => {
                let decl = self.site_of(node).ok_or(Verdict::AppRefused)?;
                let site = self
                    .dev
                    .as_ref()
                    .and_then(|d| d.sites.get(&decl).cloned())
                    .ok_or(Verdict::AppRefused)?;
                Ok(Answered::Site(site))
            }
            Question::SetToken { name, value } => {
                let Some(dev) = self.dev.as_deref_mut() else {
                    return Err(Verdict::AppRefused);
                };
                if !self
                    .plan
                    .theme
                    .iter()
                    .any(|t| self.plan.str(t.name) == name)
                {
                    return Err(Verdict::AppRefused);
                }
                dev.tokens.insert(name.clone(), value.clone());
                self.publication.changed(false);
                Ok(Answered::Texts(vec![format!("{name}={value}")]))
            }
            _ => Err(Verdict::AppRefused),
        }
    }
}

#[cfg(not(exact_native))]
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16> ShownInputs
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn shown_identity(&mut self) -> ShownIdentity {
        self.shown.captured = true;
        ShownIdentity {
            construction: self.shown.epoch.construction(self.scene.session()),
        }
    }

    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        if let Err(v) = self.shown.epoch.check_construction(
            self.scene.session(),
            &identity.construction,
            |_| true,
        ) {
            return v;
        }
        if !self.shown.captured {
            return Verdict::StaleGeneration;
        }
        let (input, secure) = input.into().into_parts();
        let event = match input {
            Event::Observed { record, .. } => {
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
