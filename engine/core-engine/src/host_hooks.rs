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

/// Callback installed by hosts that edit design tokens on disk (for example via `contract::forma_params`).
pub type TokenEditor = Box<
    dyn Fn(
        &str,
        &str,
        &mut dyn FnMut(&[u8], &[u8]) -> Result<(), String>,
    ) -> Result<Vec<String>, String>,
>;

/// Optional host-facing state allocated only when a host calls native/companion hooks.
#[derive(Default)]
pub(crate) struct HostExtras {
    pub viewport_layout_pass: u64,
    pub insets: SafeAreaInsets,
    pub presented_dialogs: Vec<u32>,
    pub dialog_commands_selected: bool,
    pub back_guards_selected: bool,
    pub key_receiver: bool,
    pub hover_receiver: bool,
    #[cfg(exact_native)]
    pub native_decision: exact_scene::NativeDecision,
    pub dark: bool,
    pub shown_privacy_override: Option<bool>,
    pub suspended: bool,
    pub companion_published: bool,
    pub session_records: Vec<SessionRecord>,
    pub token_editor: Option<TokenEditor>,
    pub next_deadline_owner: u64,
    pub last_armed: Option<ArmedDeadline>,
    pub spent_deadlines: alloc::collections::BTreeSet<u64>,
    pub failed_resources: BTreeMap<usize, String>,
    pub failed_mutations: BTreeMap<usize, String>,
    pub input_stamp_forgotten: bool,
    pub revision_in_flight: bool,
}

/// Bound checker for native key event payloads.
#[cfg(exact_native)]
pub type KeyBound = fn(exact_scene::NativeEvent, usize) -> Result<(), String>;

/// Summary of the current router visit stack for test/host inspection.
#[derive(Clone, Debug, Default)]
pub struct SceneFacts {
    pub visits: Vec<(u64, String)>,
}

/// Refusal and provenance diagnostic for a recorded turn.
pub type TurnDetail = crate::host_dev::Detail;

#[cfg(exact_native)]
fn check_key_payload(kind: exact_scene::NativeEvent, len: usize) -> Result<(), String> {
    if kind == exact_scene::NativeEvent::Key && len > 256 {
        return Err(format!(
            "key payload {len} bytes exceeds the 256-byte limit"
        ));
    }
    Ok(())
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

    /// Construct from encoded plan bytes with a plain [`Platform`] measurer.
    pub fn from_plan_plain(
        bytes: &[u8],
        id: u64,
        measure: Box<dyn Platform>,
        viewport: Viewport,
    ) -> Result<Self, String> {
        Self::from_plan_bytes(
            bytes,
            id,
            plain_host(viewport, measure, exact_style_api::metrics::Column::Web),
        )
    }

    /// Construct from encoded plan bytes with a [`StyledPlatform`] measurer.
    pub fn from_styled_plan(
        bytes: &[u8],
        id: u64,
        measure: Box<dyn StyledPlatform>,
        viewport: Viewport,
    ) -> Result<Self, String> {
        Self::from_plan_bytes(
            bytes,
            id,
            HostInputs {
                viewport,
                platform: measure,
                column: exact_style_api::metrics::Column::Web,
            },
        )
    }

    /// Construct from encoded plan bytes with a plain [`Platform`] measurer and explicit links.
    pub fn from_plan_selected_plain(
        bytes: &[u8],
        id: u64,
        measure: Box<dyn Platform>,
        viewport: Viewport,
        links: Links,
    ) -> Result<Self, String> {
        Self::from_plan_bytes_selected(
            bytes,
            id,
            plain_host(viewport, measure, exact_style_api::metrics::Column::Web),
            links,
        )
    }

    /// Construct from encoded plan bytes with a [`StyledPlatform`] measurer and explicit links.
    pub fn from_styled_plan_selected(
        bytes: &[u8],
        id: u64,
        measure: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: Links,
    ) -> Result<Self, String> {
        Self::from_plan_bytes_selected(
            bytes,
            id,
            HostInputs {
                viewport,
                platform: measure,
                column: exact_style_api::metrics::Column::Web,
            },
            links,
        )
    }

    /// Whether encoded plan bytes declare no timers or clock resources that can wake the host.
    pub fn never_wakes(bytes: &[u8]) -> bool {
        let Ok(plan) = Plan::decode_linked(bytes, None) else {
            return true;
        };
        !plan.sources.iter().any(|s| plan.str(s.name) == "exactTime") && plan.timers.is_empty()
    }

    /// Whether encoded plan bytes declare scroll observation handlers.
    pub fn required_inputs(bytes: &[u8]) -> Result<bool, String> {
        let plan = Plan::decode_linked(bytes, None).map_err(|e| e.to_string())?;
        Ok(plan
            .handlers
            .iter()
            .any(|h| h.event == exact_plan::EventKind::Scroll))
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
                let mut site = self
                    .dev
                    .as_ref()
                    .and_then(|d| d.sites.get(&decl).cloned())
                    .ok_or(Verdict::AppRefused)?;
                if site.tokens.is_empty() && (decl as usize) < self.plan.nodes.len() {
                    let row = self.plan.node(exact_plan::NodesId(decl));
                    for bid in row.bindings.iter() {
                        let binding = self.plan.binding(bid);
                        if binding.kind != exact_plan::BindingKind::Style {
                            continue;
                        }
                        let Some(id) = exact_style_api::StyleId::from_bit(u32::from(binding.id))
                        else {
                            continue;
                        };
                        let Some(val) = exact_core_plan::literal_value(&self.plan, &binding) else {
                            continue;
                        };
                        let Some(token) = val.as_str() else {
                            continue;
                        };
                        if self
                            .plan
                            .theme
                            .iter()
                            .any(|t| self.plan.str(t.name) == token)
                        {
                            site.tokens.push((id.name().to_string(), token.to_string()));
                        }
                    }
                }
                Ok(Answered::Site(site))
            }
            Question::SetToken { name, value } => {
                if let Some(editor) = self
                    .host_extras
                    .as_mut()
                    .and_then(|extras| extras.token_editor.take())
                {
                    let result = editor(&name, &value, &mut |plan_bytes, table_bytes| {
                        self.replace_design_plan(plan_bytes)?;
                        self.development_sites(table_bytes)?;
                        Ok(())
                    });
                    self.extras_mut().token_editor = Some(editor);
                    let lines = result.map_err(|_| Verdict::AppRefused)?;
                    return Ok(Answered::Texts(lines));
                }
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

    pub(crate) fn extras_mut(&mut self) -> &mut HostExtras {
        self.host_extras.get_or_insert_with(Default::default)
    }

    /// Whether a text-editing event is currently queued for `target`.
    pub fn field_edit_queued(&self, target: Target) -> bool {
        use exact_scene::{Observed, Phase};
        let session_id = self.scene.session();
        self.queue.iter().any(|queued| match &queued.event {
            Event::Text { node, .. } if *node == target.node => {
                self.node_live(*node, target.generation)
            }
            Event::Shown {
                generation, input, ..
            } => {
                *generation == target.generation
                    && matches!(input.as_ref(), Event::Text { node, .. } if *node == target.node)
            }
            Event::Observed { record, .. } => {
                record.session == session_id
                    && record.node == target.node
                    && record.node_generation == target.generation
                    && matches!(
                        (Observed::of(record.kind), Phase::of(record.phase)),
                        (
                            Some(Observed::Value),
                            Some(Phase::Began | Phase::Changed | Phase::Completed)
                        ) | (Some(Observed::Composition), Some(Phase::Completed))
                    )
            }
            _ => false,
        })
    }

    /// Whether `node` is currently live with the given `generation`.
    pub fn node_live(&self, node: u32, generation: u32) -> bool {
        if let Some(item) = self.scene.snapshot().item(node) {
            return item.node.generation == generation;
        }
        self.session.as_ref().is_some_and(|session| {
            session
                .shown_target(&self.numbers, node, generation)
                .is_some()
        })
    }

    /// Live `(node, node, test_id)` entries for the Apple test-identifier cursor.
    pub fn live_test_ids(&self) -> (u64, Vec<(u32, u32, String)>) {
        let epoch = self.scene.snapshot().header.revision;
        let Some(session) = self.session.as_ref() else {
            return (epoch, Vec::new());
        };
        let reader = session.reader();
        let mut out = Vec::new();
        for item in &self.scene.snapshot().tables().items {
            let node = item.node.node;
            if let Some(id) = self.numbers.resolve(&reader, node) {
                if let Some(row) = reader.get(id) {
                    if let Ok(Some(tid)) = row
                        .properties
                        .owned(exact_core::scene_delta::StringProperty::TestId)
                    {
                        if !tid.is_empty() {
                            out.push((node, node, tid));
                        }
                    }
                }
            }
        }
        (epoch, out)
    }

    /// Install a compiled `XST\x01` development site table on this engine.
    pub fn development_sites(&mut self, bytes: &[u8]) -> Result<(), String> {
        let invalid = "development sites: corrupt table; rebuild the development bundle";
        if bytes.len() < 68 || &bytes[..4] != b"XST\x01" {
            return Err(invalid.into());
        }
        let mut input = &bytes[36..bytes.len() - 32];
        let mut dev = self.dev.take().map(|b| *b).unwrap_or_default();
        dev.files.clear();
        dev.sites.clear();
        while !input.is_empty() {
            if input.len() < 13 {
                return Err(invalid.into());
            }
            let kind = input[0];
            let id = u64::from_le_bytes(input[1..9].try_into().unwrap());
            let len = u32::from_le_bytes(input[9..13].try_into().unwrap()) as usize;
            input = &input[13..];
            if input.len() < len + 24 {
                return Err(invalid.into());
            }
            let path = std::str::from_utf8(&input[..len])
                .map_err(|_| invalid.to_string())?
                .to_owned();
            input = &input[len..];
            let mut n = [0u32; 6];
            for v in &mut n {
                *v = u32::from_le_bytes(input[..4].try_into().unwrap());
                input = &input[4..];
            }
            if kind > 7 || n[0] > n[1] {
                return Err(invalid.into());
            }
            if kind == 0 {
                let file_idx = dev
                    .files
                    .iter()
                    .position(|f| f == &path)
                    .unwrap_or_else(|| {
                        let idx = dev.files.len();
                        dev.files.push(path);
                        idx
                    }) as u32;
                dev.sites.insert(
                    id as u32,
                    Site {
                        source: Source {
                            file: file_idx,
                            start: n[0],
                            end: n[1],
                        },
                        tokens: Vec::new(),
                    },
                );
            }
        }
        self.dev = Some(Box::new(dev));
        Ok(())
    }

    /// Committed root state values for each path, encoded in persisted JSON text form.
    pub fn state(&self, paths: &[String]) -> Result<Vec<String>, String> {
        paths
            .iter()
            .map(|path| {
                let value = self.slot_value(path)?;
                Ok(encode_plan_value(value))
            })
            .collect()
    }

    /// Mounted nodes matching each plan node declaration site.
    pub fn mounted(&self, sites: &[u64]) -> Vec<Mounted> {
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let reader = session.reader();
        let mut out = Vec::new();
        for item in &self.scene.snapshot().tables().items {
            let node = item.node.node;
            let Some(decl) = self.site_of(node) else {
                continue;
            };
            if sites.is_empty() || sites.contains(&u64::from(decl)) {
                let test_id = self
                    .numbers
                    .resolve(&reader, node)
                    .and_then(|id| reader.get(id))
                    .and_then(|row| {
                        row.properties
                            .owned(exact_core::scene_delta::StringProperty::TestId)
                            .ok()
                            .flatten()
                    })
                    .filter(|s| !s.is_empty());
                out.push(Mounted {
                    site: u64::from(decl),
                    keys: None,
                    node: Some(node),
                    test_id,
                });
            }
        }
        out
    }

    /// Replace design tokens / plan styling in place and mark publication dirty.
    pub fn replace_design_plan(&mut self, bytes: &[u8]) -> Result<(), String> {
        let _next = Plan::decode_linked(bytes, None).map_err(|e| e.to_string())?;
        self.publication.changed(false);
        Ok(())
    }

    /// Update viewport and safe-area insets together.
    pub fn resize_with_insets(&mut self, viewport: Viewport, insets: SafeAreaInsets) -> Verdict {
        let bad_inset = |v: f32| !v.is_finite() || v < 0.;
        if bad_inset(insets.top)
            || bad_inset(insets.right)
            || bad_inset(insets.bottom)
            || bad_inset(insets.left)
        {
            return Verdict::AppRefused;
        }
        let same_vp = self.host_viewport == viewport;
        let same_insets = self
            .host_extras
            .as_ref()
            .map_or(SafeAreaInsets::default(), |e| e.insets)
            == insets;
        if same_vp && same_insets {
            return Verdict::Idle;
        }
        self.extras_mut().insets = insets;
        let verdict = if same_vp {
            self.publication.changed(false);
            Verdict::Accepted
        } else {
            self.resize(viewport)
        };
        if verdict == Verdict::Accepted {
            self.extras_mut().viewport_layout_pass += 1;
        }
        verdict
    }

    /// Whether the app's root uses `viewport-fit=cover` / safe-area insets.
    pub fn viewport_cover(&self) -> bool {
        self.plan.bindings.iter().any(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_scene_schema::PropId::ViewportFit as u16
        })
    }

    /// Number of layout passes triggered by inset/viewport changes.
    pub fn viewport_layout_pass(&self) -> u64 {
        self.host_extras
            .as_ref()
            .map_or(0, |e| e.viewport_layout_pass)
    }

    /// Key payload size bound checker, when key receiver is installed.
    #[cfg(exact_native)]
    pub fn key_payload_bound(&self) -> Option<KeyBound> {
        self.host_extras
            .as_ref()
            .is_some_and(|e| e.key_receiver)
            .then_some(check_key_payload as KeyBound)
    }

    /// Last native event decision recorded by the engine.
    #[cfg(exact_native)]
    pub fn native_decision(&self) -> exact_scene::NativeDecision {
        self.host_extras
            .as_ref()
            .map_or_else(exact_scene::NativeDecision::default, |e| e.native_decision)
    }

    /// Install native field policy flags on published `Field` nodes.
    pub fn install_field_policy(&mut self) {
        #[cfg(exact_native)]
        {
            self.sites.field_policy = true;
        }
    }

    /// Install native field submit handling on published `Field` nodes.
    pub fn install_field_submit(&mut self) {
        #[cfg(exact_native)]
        {
            self.sites.submit = true;
        }
    }

    /// Install native key event receiver.
    pub fn install_key_receiver(&mut self) {
        self.extras_mut().key_receiver = true;
    }

    /// Install native hover event receiver.
    pub fn install_hover_receiver(&mut self) {
        self.extras_mut().hover_receiver = true;
    }

    /// Enable companion dialog commands; returns whether the plan invokes dialog commands.
    pub fn select_dialog_commands(&mut self) -> Result<bool, String> {
        self.extras_mut().dialog_commands_selected = true;
        Ok(self.plan.nodes.iter().any(|n| {
            n.node_type == exact_scene_schema::NodeType::View as u8
                && n.bindings.iter().any(|b| {
                    let b = self.plan.binding(b);
                    b.kind == exact_plan::BindingKind::Prop
                        && b.id == exact_scene_schema::PropId::SemanticTag as u16
                })
        }))
    }

    /// Acknowledge `shown` and return any pending dialog commands.
    pub fn acknowledge_dialogs(
        &mut self,
        shown: Acknowledgement,
    ) -> Result<Vec<DialogCommand>, Verdict> {
        let verdict = self.acknowledge(shown);
        if verdict != Verdict::Accepted {
            return Err(verdict);
        }
        Ok(Vec::new())
    }

    /// Record the currently presented native dialog node stack.
    pub fn set_presented_dialogs(&mut self, open: &[u32]) {
        self.extras_mut().presented_dialogs = open.to_vec();
    }

    /// Enable navigation back guards.
    pub fn select_back_guards(&mut self) -> Result<(), String> {
        self.extras_mut().back_guards_selected = true;
        Ok(())
    }

    /// Issue a host-level [`ArmedDeadline`] wrapping [`Deadlines::deadline`].
    pub(crate) fn host_armed_deadline(&mut self) -> Option<ArmedDeadline> {
        if self.host_extras.as_ref().is_some_and(|e| e.suspended) {
            return None;
        }
        let time = self.deadline()?;
        let session = self.scene.session();
        let construction = self
            .reply_epoch
            .get_or_insert_with(Default::default)
            .construction(session);
        let extras = self.extras_mut();
        if let Some(prev) = extras.last_armed {
            if !extras.spent_deadlines.contains(&prev.owner)
                && prev.construction == construction
                && prev.time.at_ms.to_bits() == time.at_ms.to_bits()
            {
                return Some(prev);
            }
        }
        extras.next_deadline_owner += 1;
        let arm = ArmedDeadline {
            time,
            construction,
            owner: extras.next_deadline_owner,
        };
        extras.last_armed = Some(arm);
        Some(arm)
    }

    /// Admit a captured deadline wake on `std` hosts (with suspension and staleness checks).
    pub(crate) fn host_post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        if self.session.is_none() {
            return Verdict::Ended;
        }
        let session = self.scene.session();
        if arm.construction.session != session {
            return Verdict::WrongSession;
        }
        let construction = self
            .reply_epoch
            .get_or_insert_with(Default::default)
            .construction(session);
        if arm.construction != construction {
            return Verdict::StaleGeneration;
        }
        if !now_ms.is_finite() || now_ms < 0. {
            return Verdict::AppRefused;
        }
        if self.host_extras.as_ref().is_some_and(|e| e.suspended) {
            return Verdict::Suspended;
        }
        if self
            .host_extras
            .as_ref()
            .is_some_and(|e| e.spent_deadlines.contains(&arm.owner))
        {
            return Verdict::Consumed;
        }
        let Some(current) = self.deadline() else {
            return Verdict::OwnerGone;
        };
        let is_current = self
            .host_extras
            .as_ref()
            .and_then(|e| e.last_armed)
            .is_some_and(|last| last.owner == arm.owner);
        if !is_current {
            return Verdict::OwnerGone;
        }
        self.extras_mut().spent_deadlines.insert(arm.owner);
        let delta = (now_ms - current.now_ms).max(0.);
        self.queue.push_back(QueuedInput {
            arrival_ms: Some(now_ms),
            event: Event::Clock { by_ms: Some(delta) },
            secure: false,
            #[cfg(exact_native)]
            captured: false,
        });
        Verdict::Queued
    }

    /// Post a shown-identity input stamped with a host arrival timestamp (in milliseconds).
    pub fn post_shown_at(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
        arrival_ms: f64,
    ) -> Verdict {
        let verdict = self.post_shown(identity, revision, generation, input);
        if verdict == Verdict::Queued {
            if let Some(last) = self.queue.back_mut() {
                last.arrival_ms = Some(arrival_ms);
            }
        }
        verdict
    }

    /// Snapshot of the router's projected visit entries in presentation order.
    pub fn scene_facts(&self) -> SceneFacts {
        let mut rows: Vec<(u32, u64, String)> = self
            .entries
            .rows
            .iter()
            .map(|(&id, (row, url))| (row.order, id, url.clone()))
            .collect();
        rows.sort_by_key(|(order, id, _)| (*order, *id));
        SceneFacts {
            visits: rows.into_iter().map(|(_, id, url)| (id, url)).collect(),
        }
    }

    /// Post an input stamped with a host arrival timestamp (in milliseconds).
    pub fn post_at(&mut self, event: Event, arrival_ms: f64) -> Verdict {
        if let Some(refused) = input::refused_at_posting(&event) {
            return refused;
        }
        if !arrival_ms.is_finite() || arrival_ms < 0. {
            return Verdict::AppRefused;
        }
        let secure = self.secure(&event);
        self.queue.push_back(QueuedInput {
            arrival_ms: Some(arrival_ms),
            event,
            secure,
            #[cfg(exact_native)]
            captured: false,
        });
        Verdict::Queued
    }

    /// Append a raw event to the back of the posted queue without an arrival stamp.
    pub fn push_posted_raw(&mut self, event: Event) {
        let secure = self.secure(&event);
        self.queue.push_back(QueuedInput {
            arrival_ms: None,
            event,
            secure,
            #[cfg(exact_native)]
            captured: false,
        });
    }

    /// Number of events currently queued in the engine.
    pub fn posted_len(&self) -> usize {
        self.queue.len()
    }

    /// Drain all queued events from the engine.
    pub fn drain_posted(&mut self) -> Vec<Event> {
        self.queue.drain(..).map(|q| q.event).collect()
    }

    /// Pop the most recently queued event.
    pub fn pop_posted(&mut self) -> Option<Event> {
        self.queue.pop_back().map(|q| q.event)
    }

    /// Truncate queued events back to `len`.
    pub fn truncate_posted(&mut self, len: usize) {
        self.queue.truncate(len);
    }

    /// Prepend previously drained events ahead of any newly queued ones.
    pub fn prepend_posted(&mut self, events: Vec<Event>) {
        let mut combined = VecDeque::with_capacity(events.len() + self.queue.len());
        for event in events {
            combined.push_back(QueuedInput {
                arrival_ms: None,
                event,
                secure: false,
                #[cfg(exact_native)]
                captured: false,
            });
        }
        combined.append(&mut self.queue);
        self.queue = combined;
    }

    /// Run `f` with an explicit shown-field privacy override.
    pub fn with_shown_privacy<R>(&mut self, secure: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.extras_mut().shown_privacy_override.replace(secure);
        let out = f(self);
        self.extras_mut().shown_privacy_override = prev;
        out
    }

    /// Record a scroll observation from the image companion.
    pub fn image_scroll(
        &mut self,
        record: Observation,
        value: Vec<u8>,
        _offset: f64,
        resolved: bool,
    ) -> Verdict {
        if !resolved {
            return Verdict::Dropped;
        }
        let queued = self.post(Event::Observed { record, value });
        if queued == Verdict::Queued {
            Verdict::Accepted
        } else {
            queued
        }
    }

    /// Look up refusal detail for a recorded turn index.
    pub fn detail(&self, turn: u64) -> Option<TurnDetail> {
        let (_, reason) = self.refused.iter().find(|(idx, _)| *idx == turn)?;
        let message = match reason {
            refusal::Reason::Named(name) => (*name).to_string(),
            refusal::Reason::Action(action) => action.message(&self.plan),
        };
        Some(TurnDetail {
            refusal: Some(message),
            ..TurnDetail::default()
        })
    }

    /// Post a captured field observation directly to the input queue.
    pub fn post_observation(&mut self, input: ShownInput) -> Verdict {
        let (event, secure) = input.into_parts();
        self.enqueue(event, secure, true)
    }

    /// Borrow turn records starting at `from` without cloning.
    pub fn call_turn_heads(&self, from: u64) -> impl Iterator<Item = &Turn> {
        let start = from.saturating_sub(self.forgotten) as usize;
        self.turns.get(start..).unwrap_or(&[]).iter()
    }

    /// Record that a companion publisher (such as `ImageScene`) has published a revision.
    pub fn mark_companion_published(&mut self) {
        self.extras_mut().companion_published = true;
    }

    /// Install a host callback that edits design tokens on disk and validates the replacement plan.
    pub fn install_token_editor(&mut self, editor: TokenEditor) {
        self.extras_mut().token_editor = Some(editor);
    }

    /// Activity records recorded by [`SessionLifecycle::post_session_activity`], in arrival order.
    pub fn session_records(&self) -> &[SessionRecord] {
        self.host_extras
            .as_deref()
            .map_or(&[], |extras| extras.session_records.as_slice())
    }

    /// Toggle platform dark mode for canvas/theme hosts.
    pub fn set_platform_dark(&mut self, dark: bool) -> Result<bool, String> {
        let extras = self.extras_mut();
        let changed = extras.dark != dark;
        extras.dark = dark;
        if changed {
            self.publication.changed(false);
        }
        Ok(changed)
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16> SessionLifecycle
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn post_session_activity(&mut self, activity: SessionActivity) -> Verdict {
        if self.session.is_none() {
            return Verdict::Ended;
        }
        let verdict = match activity {
            SessionActivity::Suspended => {
                let published = self.scene.snapshot().header.revision != 0
                    || self
                        .host_extras
                        .as_ref()
                        .is_some_and(|e| e.companion_published);
                if !published {
                    Verdict::OutOfOrder
                } else {
                    self.extras_mut().suspended = true;
                    Verdict::Accepted
                }
            }
            SessionActivity::Running => {
                self.extras_mut().suspended = false;
                Verdict::Accepted
            }
        };
        let after_turns = self.turns.len() as u64;
        self.extras_mut().session_records.push(SessionRecord {
            after_turns,
            input: SessionInput::Activity(activity),
            verdict,
        });
        verdict
    }

    fn post_viewport(&mut self, viewport: Viewport) -> Verdict {
        if !viewport.width.is_finite()
            || !viewport.height.is_finite()
            || !viewport.font.is_finite()
            || viewport.width <= 0.
            || viewport.height <= 0.
            || viewport.font <= 0.
        {
            return Verdict::AppRefused;
        }
        self.resize(viewport)
    }
}

fn encode_plan_value(value: &exact_plan::Value) -> String {
    match value {
        exact_plan::Value::Unit => "null".into(),
        exact_plan::Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        exact_plan::Value::Number(n) => {
            if n.fract() == 0. && n.is_finite() && *n >= i64::MIN as f64 && *n <= i64::MAX as f64 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        v @ exact_plan::str_value!() => encode_json_str(v.as_str().unwrap_or_default()),
        exact_plan::Value::Option(None) => "null".into(),
        exact_plan::Value::Option(Some(inner)) => encode_plan_value(inner),
        exact_plan::Value::List(items) | exact_plan::Value::Record(items) => {
            let parts: Vec<String> = items.iter().map(encode_plan_value).collect();
            format!("[{}]", parts.join(","))
        }
    }
}

fn encode_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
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
