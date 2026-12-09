//! Opt-in development compilation, provenance, turn detail, and read-only style snapshot
//! surface on [`CoreEngine`]. Compiled only when the `development` feature is enabled
//! outside `exact_core_no_std` and `exact_core_product` builds, so no product links any
//! compiler or runner development symbols.
use super::*;
use contract::resolved_use::{EnclosingArm, ResolvedNode, UseViews};
use contract::{ComponentLocations, DevelopmentLocation, DevelopmentTable, SourceMap};
use exact_core::scene_delta::StringProperty;
use exact_plan::{ComponentUsesId, EventKind, Opcode, Plan, RegionKind, SlotsId, Value};
use exact_runner::runner::{persist, Carried};
use exact_runner::{
    agent, Answer, DataError, DataSource, Request, Runner, Store, Target as RunnerTarget,
};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// One turn's detail, beside the turn of the same index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    /// The test id of the node the input was aimed at.
    pub target: Option<String>,
    /// The action the node's handler for the input names.
    pub handler: Option<String>,
    /// Each write's value before the turn, in the turn's order; none at launch.
    pub old: Vec<Option<String>>,
    /// The cause of a refused turn or a dropped command in an accepted turn.
    pub refusal: Option<String>,
}

/// A declaration's kind, as the source map lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Declaration {
    Slot,
    Resource,
    Action,
}

/// One-based `file:line:col`, using the source's public identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

/// A presented mount and its nearest ancestor with a mount identity.
pub type SelectionMount = (Mounted, Option<Node>);

/// A region that keeps a declared node out of the scene now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    /// The plan site of the node it excludes.
    pub site: u64,
    /// The compiled use of the declaration, if it is shared.
    pub use_id: Option<u32>,
    /// Public source file and byte extent of that caller, when retained.
    pub caller: Option<(String, std::ops::Range<u32>)>,
    /// The region, as the development table numbers it.
    pub region: u64,
    /// `condition` for an `if`, `list` for a `for`, `match` for a `match`.
    pub kind: &'static str,
    /// What the subject is now: `false` or `true` for a condition whose other arm is
    /// taken, `empty` for a list, `none` or `some` for a match.
    pub now: &'static str,
    /// The state paths the subject reads, through derives and the lists it is inside.
    pub reads: Vec<String>,
}

type Declarations = BTreeMap<(Declaration, String), Place>;

struct Locations {
    table: DevelopmentTable,
    uses: Option<ComponentLocations>,
}

/// An app compiled once: its plan and its development source map, from which
/// [`CoreEngine::compiled`] builds each engine without recompiling.
pub struct Compiled {
    directory: PathBuf,
    plan: Plan,
    locations: Rc<Locations>,
    declarations: Declarations,
}

impl Compiled {
    /// Compile `app`, an app's `app.contract`, with its development source map.
    pub fn new(app: &Path) -> Result<Self, String> {
        Self::with_refusal(app, |error| error.to_string())
    }

    /// Compile with the calling host's source diagnostic renderer.
    pub fn with_refusal(
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        Self::with_refusal_in(&mut contract::CompileCtx::default(), app, refuse)
    }

    /// Compile with an explicit [`contract::CompileCtx`] and the calling host's diagnostic renderer (`P12`).
    pub fn with_refusal_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let (plan, map) = ctx.compile_path_mapped(app).map_err(refuse)?;
        Self::from_map(app, plan, &map)
    }

    /// Keep declaration provenance for checks, without recording caller locations.
    pub fn for_verification(app: &Path) -> Result<Self, String> {
        Self::verification_with_refusal(app, |error| error.to_string())
    }

    /// Keep verification sites and let the host classify compiler refusals.
    pub fn verification_with_refusal(
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        Self::verification_with_refusal_in(&mut contract::CompileCtx::default(), app, refuse)
    }

    /// Keep verification sites using an explicit [`contract::CompileCtx`] (`P12`).
    pub fn verification_with_refusal_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let (plan, map) = ctx.compile_path_for_verification(app).map_err(refuse)?;
        Self::from_map(app, plan, &map)
    }

    fn from_map(app: &Path, plan: Plan, map: &SourceMap) -> Result<Self, String> {
        let directory = app
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        Self::mapped(plan, map, directory)
    }

    /// The compiled plan.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// An app compiled elsewhere: `plan` with the source `map` and its capture mode,
    /// named against the app's canonical `directory`.
    pub fn mapped<D: Into<PathBuf>>(
        plan: Plan,
        map: &SourceMap,
        directory: D,
    ) -> Result<Self, String> {
        let bytes = plan.encode();
        let declarations = parse_declarations(&map.declarations_json()?);
        let (table_bytes, uses) = if map.captures_callers() {
            (
                map.development_table_with_uses(&bytes, false)?,
                Some(map.component_locations()?),
            )
        } else {
            (map.verification_table(&bytes)?, None)
        };
        let table = SourceMap::read_development_table(&table_bytes, &bytes)?;
        Ok(Self {
            directory: directory.into(),
            plan,
            locations: Rc::new(Locations { table, uses }),
            declarations,
        })
    }
}

pub(super) struct DevState {
    directory: PathBuf,
    locations: Rc<Locations>,
    declarations: Declarations,
    files: Vec<PathBuf>,
    details: BTreeMap<u64, Detail>,
    pub(super) viewport: Viewport,
    #[cfg(debug_assertions)]
    visits: core::cell::Cell<usize>,
}

impl DevState {
    fn from_compiled(app: &Compiled, viewport: Viewport) -> Self {
        Self {
            directory: app.directory.clone(),
            locations: app.locations.clone(),
            declarations: app.declarations.clone(),
            files: Vec::new(),
            details: BTreeMap::new(),
            viewport,
            #[cfg(debug_assertions)]
            visits: Default::default(),
        }
    }

    fn from_table(table: DevelopmentTable, viewport: Viewport) -> Self {
        Self {
            directory: PathBuf::from("."),
            locations: Rc::new(Locations { table, uses: None }),
            declarations: BTreeMap::new(),
            files: Vec::new(),
            details: BTreeMap::new(),
            viewport,
            #[cfg(debug_assertions)]
            visits: Default::default(),
        }
    }

    fn at_node(&mut self, declaration: u32) -> Option<Source> {
        let site = self.locations.table.get(0, u64::from(declaration))?;
        Some(intern_location(
            Path::new(&site.path),
            site.range,
            &mut self.files,
        ))
    }
}

fn intern_location(path: &Path, [start, end]: [u32; 2], files: &mut Vec<PathBuf>) -> Source {
    let index = files
        .iter()
        .position(|file| file == path)
        .unwrap_or(files.len());
    if index == files.len() {
        files.push(path.into());
    }
    Source {
        file: index as u32,
        start,
        end,
    }
}

fn parse_declarations(json: &str) -> Declarations {
    let Ok(map) = serde_json::from_str::<Json>(json) else {
        return Declarations::new();
    };
    let kinds = [
        ("slots", Declaration::Slot),
        ("resources", Declaration::Resource),
        ("actions", Declaration::Action),
    ];
    let mut out = Declarations::new();
    for (key, kind) in kinds {
        for (name, at) in map[key].as_object().into_iter().flatten() {
            let Some(file) = at["file"].as_str() else {
                continue;
            };
            let number = |k: &str| at[k].as_u64().unwrap_or_default() as u32;
            out.insert(
                (kind, name.clone()),
                Place {
                    file: file.into(),
                    line: number("line"),
                    col: number("col"),
                },
            );
        }
    }
    out
}

/// Monospace platform adapter matching `exact_kernel::MonospaceMeasurer::default()`.
struct Monospace;

impl exact_scene::text::StyledPlatform for Monospace {
    fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
        use exact_kernel::TextMeasurer;
        let m = exact_kernel::MonospaceMeasurer::default().measure(request);
        Metrics {
            width: m.width,
            height: m.height,
            baseline: m.first_baseline.unwrap_or(m.height),
        }
    }
}

/// Read-only snapshot data source feeding a synced inspection [`Runner`] from a live
/// [`CoreEngine`] session's committed resource values and failures.
pub struct SnapshotSource {
    resources: Vec<ResourceSnap>,
}

enum ResourceSnap {
    Ready(Value),
    Failed(String),
    Pending,
}

impl DataSource for SnapshotSource {
    fn answers_accounts() -> bool {
        true
    }

    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn answer_for(
        &mut self,
        target: RunnerTarget,
        _: &mut Store,
        source: &str,
        _: &[Value],
    ) -> Result<Answer, DataError> {
        if let RunnerTarget::Resource(index) = target {
            if let Some(state) = self.resources.get(index) {
                return match state {
                    ResourceSnap::Ready(value) => Ok(Answer::Now(value.clone())),
                    ResourceSnap::Failed(message) => Err(DataError::Unavailable(message.clone())),
                    ResourceSnap::Pending => Ok(Answer::Later(Request::get(&format!(
                        "https://snapshot.invalid/{source}"
                    )))),
                };
            }
        }
        Ok(Answer::Later(Request::get(&format!(
            "https://snapshot.invalid/{source}"
        ))))
    }
}

impl CoreEngine {
    /// Compile `app` (`app.contract`) and open a development [`CoreEngine`] on it.
    pub fn from_app(app: &Path, session: u64) -> Result<Self, String> {
        Self::compiled(&Compiled::new(app)?, session)
    }

    /// Compile `app` (`app.contract`) using an explicit [`contract::CompileCtx`] (`P12`).
    pub fn from_app_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        session: u64,
    ) -> Result<Self, String> {
        Self::compiled(
            &Compiled::with_refusal_in(ctx, app, |error| error.to_string())?,
            session,
        )
    }

    /// Construct a development [`CoreEngine`] from a precompiled [`Compiled`] app.
    pub fn compiled(app: &Compiled, session: u64) -> Result<Self, String> {
        let host = HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Monospace),
            column: exact_core_plan::StyleColumn::Web,
        };
        let mut engine = Self::new_origin(app.plan.clone(), session, host, false)?;
        engine.dev = Some(Box::new(DevState::from_compiled(app, DEFAULT_VIEWPORT)));
        Ok(engine)
    }

    /// Construct a development [`CoreEngine`] with account sources admitted and enabled.
    pub fn compiled_with_accounts(app: &Compiled, session: u64) -> Result<Self, String> {
        let host = HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(Monospace),
            column: exact_core_plan::StyleColumn::Web,
        };
        let mut engine = Self::new_with_accounts(app.plan.clone(), session, host)?;
        engine.dev = Some(Box::new(DevState::from_compiled(app, DEFAULT_VIEWPORT)));
        Ok(engine)
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn install_dev_table(&mut self, bytes: &[u8], plan: &[u8]) -> Result<(), String> {
        let table = SourceMap::read_development_table(bytes, plan)?;
        let viewport = self.current_viewport();
        self.dev = Some(Box::new(DevState::from_table(table, viewport)));
        Ok(())
    }

    pub(super) fn current_viewport(&self) -> Viewport {
        if let Some(dev) = &self.dev {
            return dev.viewport;
        }
        Viewport {
            width: self.viewport.width as f32 / 64.,
            height: self.viewport.height as f32 / 64.,
            font: DEFAULT_VIEWPORT.font,
        }
    }

    pub(super) fn forget_dev_details(&mut self, before: u64) {
        if let Some(dev) = &mut self.dev {
            dev.details.retain(|&index, _| index >= before);
        }
    }

    pub(super) fn dev_sources(&self) -> Vec<String> {
        let Some(dev) = &self.dev else {
            return Vec::new();
        };
        dev.files
            .iter()
            .map(|p| {
                p.strip_prefix(&dev.directory)
                    .unwrap_or(p)
                    .display()
                    .to_string()
            })
            .collect()
    }

    pub(super) fn dev_site(&mut self, node: Node) -> Option<Site> {
        let session = self.session.as_ref()?;
        let id = self.numbers.resolve(&session.reader(), node)?;
        let (_, site) = self.sites.site(session.core(), id)?;
        let declaration = site.declaration;
        if declaration == exact_core_plan::lists::VIEW {
            return None;
        }
        let (orig_declaration, use_id) = match self.origin.as_ref() {
            Some(origin) => {
                let (n, u) = origin.node(declaration);
                (n.0, u)
            }
            None => (declaration, None),
        };
        #[cfg(debug_assertions)]
        if !self.plan().component_uses.is_empty() {
            if let Some(dev) = self.dev.as_ref() {
                dev.visits.set(dev.visits.get() + 1);
            }
        }
        let tokens = self
            .read_style_snapshot(node, |runner, _, runner_node, _| {
                let style: Json =
                    serde_json::from_str(&agent::node(runner, runner_node)).unwrap_or_default();
                let tokens = style["style"]
                    .as_object()
                    .into_iter()
                    .flat_map(|map| map.iter())
                    .filter_map(|(k, v)| Some((k.clone(), v["token"]["text"].as_str()?.into())))
                    .collect();
                Ok(tokens)
            })
            .unwrap_or_default();
        let dev = self.dev.as_mut()?;
        let source = dev.at_node(orig_declaration)?;
        let instance = use_id.and_then(|u| {
            let (path, range) = dev.locations.uses.as_ref()?.get(ComponentUsesId(u))?;
            let path = path.to_path_buf();
            let source = intern_location(&path, range, &mut dev.files);
            let file = dev
                .files
                .get(source.file as usize)
                .and_then(|p| p.to_str())
                .map(str::to_owned);
            Some(exact_engine_api::ComponentUseSource {
                use_id: u,
                file,
                source,
            })
        });
        let contract_revision = instance
            .as_ref()
            .and_then(|_| dev.locations.table.contract_revision().map(str::to_owned));
        Some(Site {
            source,
            tokens,
            contract_revision,
            instance,
        })
    }

    pub(super) fn dev_aim_input(
        &self,
        event: &Event,
    ) -> Option<(Option<String>, Option<String>, Vec<(String, String)>)> {
        self.dev.as_ref()?;
        let session = self.session.as_ref()?;
        let (node, kind) = match event {
            #[cfg(exact_native)]
            Event::Native { target, kind, .. } => (
                target.node,
                match kind {
                    exact_scene::NativeEvent::Activate => EventKind::Press,
                    exact_scene::NativeEvent::Close => EventKind::Close,
                    exact_scene::NativeEvent::RequestClose => EventKind::Cancel,
                    exact_scene::NativeEvent::Navigate => EventKind::Navigate,
                    exact_scene::NativeEvent::Key => EventKind::Key,
                    exact_scene::NativeEvent::HoverEnter | exact_scene::NativeEvent::HoverLeave => {
                        EventKind::Hover
                    }
                    exact_scene::NativeEvent::SwipeRight => EventKind::Swiperight,
                    exact_scene::NativeEvent::SwipeLeft => EventKind::Swipeleft,
                    exact_scene::NativeEvent::DetentRelease => EventKind::Detentrelease,
                    exact_scene::NativeEvent::HeightRelease => EventKind::Heightrelease,
                    exact_scene::NativeEvent::TransformRelease => EventKind::Transformrelease,
                    exact_scene::NativeEvent::DoubleTap => EventKind::Dblclick,
                    exact_scene::NativeEvent::LongPress => EventKind::Longpress,
                    exact_scene::NativeEvent::PanRelease => EventKind::Panrelease,
                    exact_scene::NativeEvent::ReorderDrop => EventKind::Reorderdrop,
                    #[cfg(exact_canvas_field_events)]
                    exact_scene::NativeEvent::Focus => EventKind::Focus,
                    #[cfg(exact_canvas_field_events)]
                    exact_scene::NativeEvent::Blur => EventKind::Blur,
                },
            ),
            Event::Press { node } => (*node, EventKind::Press),
            Event::Text { node, .. } => (*node, EventKind::Input),
            #[cfg(exact_native)]
            Event::Submit { target } => (target.node, EventKind::Submit),
            Event::Scroll { node, .. } => (*node, EventKind::Reachend),
            _ => (0, EventKind::Press),
        };
        let (target, handler) = if node != 0 {
            let reader = session.reader();
            if let Some(id) = self.numbers.resolve(&reader, node) {
                let target = reader
                    .get(id)
                    .and_then(|row| row.properties.owned(StringProperty::TestId).ok().flatten());
                let handler = self.sites.site(session.core(), id).and_then(|(_, site)| {
                    let plan = &*self.plan;
                    let row = plan.nodes.get(site.declaration as usize)?;
                    let h = row
                        .handlers
                        .iter()
                        .map(|h| plan.handler(h))
                        .find(|h| h.event == kind)?;
                    Some(plan.str(plan.action(h.action).name).to_string())
                });
                (target, handler)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let old = self.dev_snapshot_slots().unwrap_or_default();
        Some((target, handler, old))
    }

    pub(super) fn dev_snapshot_slots(&self) -> Option<Vec<(String, String)>> {
        self.dev.as_ref()?;
        let session = self.session.as_ref()?;
        Some(
            self.plan
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.owner.is_none())
                .filter_map(|(i, s)| {
                    let val = session.slot(SlotsId(i as u32))?;
                    let mut text = String::new();
                    exact_core_plan::untyped(val, &mut text);
                    Some((self.plan.str(s.name).to_string(), text))
                })
                .collect(),
        )
    }

    pub(super) fn record_dev_detail(
        &mut self,
        index: u64,
        target: Option<String>,
        handler: Option<String>,
        write_count: usize,
    ) {
        if self.dev.is_none() {
            return;
        }
        let refusal = self.reason(index).map(|reason| match reason {
            refusal::Reason::Named(key) => (*key).to_string(),
            refusal::Reason::Message(msg) => msg.clone(),
            refusal::Reason::Action(action) => action.message(&self.plan),
        });
        if let Some(dev) = &mut self.dev {
            dev.details.insert(
                index,
                Detail {
                    target,
                    handler,
                    old: vec![None; write_count],
                    refusal,
                },
            );
        }
    }

    pub(super) fn attach_write_sources(&mut self, writes: &mut [Write], pcs: &[Option<u64>]) {
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        for (write, pc) in writes.iter_mut().zip(pcs.iter()) {
            let Some(raw) = *pc else {
                continue;
            };
            let action = (raw >> 32) as u32;
            let offset = raw & 0xffff_ffff;
            let orig_action = self.origin.as_ref().map_or(action, |o| o.action(action));
            let key = (u64::from(orig_action) << 32) | offset;
            if let Some(site) = dev.locations.table.get(1, key) {
                write.source = Some(intern_location(
                    Path::new(&site.path),
                    site.range,
                    &mut dev.files,
                ));
            }
        }
    }

    pub(super) fn patch_dev_detail(
        &mut self,
        index: u64,
        target: Option<String>,
        handler: Option<String>,
        old_slots: Vec<(String, String)>,
        secure: bool,
    ) {
        let writes: Vec<String> = self
            .turns
            .iter()
            .rev()
            .find(|t| t.index == index)
            .map(|t| t.writes.iter().map(|w| w.slot.clone()).collect())
            .unwrap_or_default();
        let Some(dev) = &mut self.dev else {
            return;
        };
        let Some(detail) = dev.details.get_mut(&index) else {
            return;
        };
        detail.target = target;
        detail.handler = handler;
        let mask = cfg!(exact_native) && secure;
        detail.old = writes
            .iter()
            .map(|name| {
                let before = old_slots
                    .iter()
                    .find(|(slot, _)| slot == name)
                    .map(|(_, val)| val.clone());
                if mask && before.is_some() {
                    Some("\"•••\"".into())
                } else {
                    before
                }
            })
            .collect();
        if mask && detail.refusal.is_some() {
            detail.refusal = Some("secure input was refused".into());
        }
    }

    /// Borrow the open engine's running plan and app directory for development reads.
    pub fn read_development<T>(
        &self,
        read: impl FnOnce(&Plan, &Path) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.session.is_none() {
            return Err("open a URL before reading development facts".into());
        }
        let app = self
            .dev
            .as_ref()
            .map_or(Path::new("."), |d| d.directory.as_path());
        read(self.plan(), app)
    }

    /// Read-only scene table projection of the live session, without mutating publication flight.
    pub fn walk(&self) -> Result<Option<exact_scene::Tables>, String> {
        let Some(session) = &self.session else {
            return Ok(None);
        };
        let mut numbers = self.numbers.clone();
        let projection =
            self.sites
                .project::<EDITS>(&session.style_reader(), &self.entries, &mut numbers)?;
        #[cfg(debug_assertions)]
        if let Some(dev) = self.dev.as_ref() {
            dev.visits
                .set(dev.visits.get() + projection.tables.items.len());
        }
        #[cfg(not(exact_native))]
        self.scene.mark_input_stamp();
        Ok(Some(projection.tables))
    }

    /// The active screen's text, in the scene's reading order, for development sessions.
    pub fn screen(&self) -> Result<Vec<String>, String> {
        let tables = self
            .walk()?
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

    /// The committed value of each named root state, in the persisted text form.
    pub fn state(&self, paths: &[String]) -> Result<Vec<String>, String> {
        let session = self
            .session
            .as_ref()
            .ok_or("open the app before reading its state")?;
        paths
            .iter()
            .map(|path| {
                let value = session.slot_by_name(path).ok_or_else(|| {
                    format!("state `{path}` is not declared by the running app; reopen it")
                })?;
                let mut text = String::new();
                persist::encode(value, &mut text);
                Ok(text)
            })
            .collect()
    }

    /// The persisted state schema JSON for the running plan.
    #[cfg(feature = "state-schema")]
    pub fn state_schema(&self) -> Result<String, String> {
        self.read_development(|plan, _| persist::state_schema(plan))
    }

    /// The detail of turn `turn`; none without the development source map.
    pub fn detail(&self, turn: u64) -> Option<&Detail> {
        self.dev.as_ref()?.details.get(&turn)
    }

    /// Where the slot, resource or action `name` was declared.
    pub fn declared(&self, kind: Declaration, name: &str) -> Option<Place> {
        self.dev
            .as_ref()?
            .declarations
            .get(&(kind, name.to_string()))
            .cloned()
    }

    /// A source range's start, as a place, read from the file it names.
    pub fn source_place(&self, source: Source) -> Option<Place> {
        let dev = self.dev.as_ref()?;
        let file = dev.files.get(source.file as usize)?;
        let text = std::fs::read_to_string(dev.directory.join(file)).ok()?;
        let before = text.get(..source.start as usize)?;
        let line = before.matches('\n').count() as u32 + 1;
        let col = (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32 + 1;
        let file = file
            .strip_prefix(&dev.directory)
            .unwrap_or(file)
            .display()
            .to_string();
        Some(Place { file, line, col })
    }

    /// The place of plan node `id` (kind 0) or plan region `id` (kind 2).
    pub fn located(&self, kind: u8, id: u64) -> Option<Place> {
        let site = self.dev.as_ref()?.locations.table.get(kind, id)?;
        let [line, col, ..] = site.position;
        Some(Place {
            file: site.path.clone(),
            line,
            col,
        })
    }

    /// The public extents of a shared use's enclosing callers when unique.
    pub fn enclosing_callers(&self, id: u32) -> Option<impl Iterator<Item = (&Path, [u32; 2])>> {
        self.dev
            .as_ref()?
            .locations
            .uses
            .as_ref()?
            .enclosing(ComponentUsesId(id))
    }

    /// Node and call locations from the mounted development publication.
    pub fn development_locations(
        &self,
    ) -> Option<(&DevelopmentTable, Option<&ComponentLocations>)> {
        let dev = self.dev.as_ref()?;
        Some((&dev.locations.table, dev.locations.uses.as_ref()))
    }

    /// Check a local Contract source reading before using it with this publication.
    pub fn check_contract_revision(&self, revision: &str, file: &str) -> Result<(), String> {
        let current = self
            .development_locations()
            .and_then(|(table, _)| table.contract_revision());
        if current == Some(revision) {
            return Ok(());
        }
        Err(format!(
            "{file}: the source differs from the mounted publication; reopen the app"
        ))
    }

    /// Read and reset the work counted by development scene and site reads.
    #[cfg(debug_assertions)]
    pub fn take_development_visits(&self) -> usize {
        self.dev.as_ref().map_or(0, |dev| dev.visits.replace(0))
    }

    /// Every node of the current scene, in tree order; none without the source map.
    pub fn scene(&self) -> Vec<Mounted> {
        self.mounts::<false, _>(|_| true, |mount, _| mount)
    }

    /// The current scene's mounts in tree order with their mounted ancestry.
    pub fn selection_scene(&self) -> Vec<SelectionMount> {
        self.mounts::<true, _>(|_| true, |mount, parent| (mount, parent))
    }

    /// Every node of the current scene that one of the plan sites `sites` made, in tree
    /// order, each with the keys of the rows it is in; none without the source map.
    pub fn mounted(&self, sites: &[u64]) -> Vec<Mounted> {
        self.mounts::<false, _>(|site| sites.contains(&site), |mount, _| mount)
    }

    /// The declarations and mounted nodes made by a public source position.
    pub fn mounted_at(
        &self,
        file: &str,
        line: u32,
        col: u32,
    ) -> Option<(DevelopmentLocation, Vec<u64>, Vec<Mounted>)> {
        let declared = self.dev.as_ref()?.locations.table.nodes_at(file, line, col);
        let location = declared.first()?.1.clone();
        let sites: Vec<_> = declared.into_iter().map(|(site, _)| site).collect();
        let nodes = self.mounted(&sites);
        Some((location, sites, nodes))
    }

    /// The plain mount identities for a plan without shared uses.
    pub fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>> {
        if !self.plan().component_uses.is_empty() {
            return None;
        }
        Some(self.mounts::<false, _>(
            |_| true,
            |mount, _| (mount.site, mount.keys.unwrap_or_default()),
        ))
    }

    fn mounts<const ANCESTRY: bool, T>(
        &self,
        keep: impl Fn(u64) -> bool,
        read: impl Fn(Mounted, Option<Node>) -> T,
    ) -> Vec<T> {
        let Some(dev) = self.dev.as_ref() else {
            return Vec::new();
        };
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let core = session.core();
        let reader = session.reader();
        let mut stack: Vec<(exact_core::SlotId, Option<Node>)> = self
            .sites
            .roots
            .iter()
            .rev()
            .copied()
            .map(|id| (id, None))
            .collect();
        let mut out = Vec::new();
        while let Some((id, parent)) = stack.pop() {
            let Some(row) = reader.get(id) else {
                continue;
            };
            #[cfg(debug_assertions)]
            dev.visits.set(dev.visits.get() + 2);
            let mut next_parent = parent;
            if let Some((_, site)) = self.sites.site(core, id) {
                if site.declaration != exact_core_plan::lists::VIEW {
                    let node = self.numbers.held(id).or_else(|| reader.number(id));
                    let (site_id, use_id) = match self.origin.as_ref() {
                        Some(origin) => {
                            let (orig, u) = origin.node(site.declaration);
                            (u64::from(orig.0), u)
                        }
                        None => (u64::from(site.declaration), None),
                    };
                    if keep(site_id) {
                        let keys = row_keys_for(core, id);
                        let test_id = row.properties.owned(StringProperty::TestId).ok().flatten();
                        out.push(read(
                            Mounted {
                                use_id,
                                site: site_id,
                                keys: Some(keys),
                                node,
                                test_id,
                            },
                            if ANCESTRY { parent } else { None },
                        ));
                    }
                    if ANCESTRY {
                        next_parent = node.or(parent);
                    }
                }
            }
            let order = reader.child_order(id);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push((child, next_parent));
                }
            }
        }
        let _ = dev;
        out
    }

    /// For each plan node whose test id is the literal `test_id`, the outermost region on
    /// its path whose arm is inactive; none when the plan declares no such node.
    pub fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>> {
        let dev = self.dev.as_ref()?;
        let plan = self.plan();
        let views = UseViews::new(plan);
        let declared: Vec<_> = views
            .nodes()
            .filter(|n| n.test_id().as_deref() == Some(test_id))
            .collect();
        if declared.is_empty() {
            return None;
        }
        let live = self
            .snapshot_runner()
            .ok()
            .map_or_else(BTreeSet::new, |runner| runner.active_regions());
        let view = exact_plan::PlanView::new(plan);
        let mut out = Vec::new();
        let mut files = Vec::new();
        for node in declared {
            let mut frame_reads = Vec::new();
            for (depth, scope) in node.arms().iter().enumerate() {
                let arm = scope.id;
                let region = plan.arm(arm).region;
                let r = plan.region(region);
                let index = view
                    .region_arms(region)
                    .iter()
                    .position(|&a| a == arm)
                    .unwrap_or(0);
                let reads =
                    subject_reads(plan, &node, r.subject, &node.arms()[..depth], &frame_reads);
                if live.contains(&(region, index, scope.use_id)) {
                    frame_reads.push(match r.kind {
                        RegionKind::Each | RegionKind::CollectionEach | RegionKind::Match => reads,
                        RegionKind::When | RegionKind::WithContext => Vec::new(),
                    });
                    continue;
                }
                let (kind, now) = match (r.kind, index) {
                    (RegionKind::When, 0) => ("condition", "false"),
                    (RegionKind::When, _) => ("condition", "true"),
                    (RegionKind::Each | RegionKind::CollectionEach, _) => ("list", "empty"),
                    (RegionKind::Match, 0) => ("match", "none"),
                    (RegionKind::Match, _) => ("match", "some"),
                    (RegionKind::WithContext, _) => ("context", "inactive"),
                };
                let caller = node.use_id.and_then(|id| {
                    let source = if let Some(uses) = &dev.locations.uses {
                        let (path, range) = uses.get(id)?;
                        intern_location(path, range, &mut files)
                    } else {
                        let site = dev.locations.table.component_use(id)?;
                        intern_location(Path::new(&site.path), site.range, &mut files)
                    };
                    let file = files.get(source.file as usize)?.to_str()?;
                    Some((file.to_owned(), source.start..source.end))
                });
                out.push(Exclusion {
                    site: u64::from(node.node.0),
                    use_id: node.use_id.map(|id| id.0),
                    caller,
                    region: u64::from(region.0),
                    kind,
                    now,
                    reads,
                });
                break;
            }
        }
        Some(out)
    }

    /// Build a read-only reference [`Runner`] synced to this engine's committed state and
    /// pass `(runner, plan, core_to_runner, runner_to_core)` to `read`.
    pub fn read_snapshot_runner<T>(
        &self,
        read: impl FnOnce(
            &Runner<SnapshotSource>,
            &Plan,
            &HashMap<Node, Node>,
            &HashMap<Node, Node>,
        ) -> Result<T, String>,
    ) -> Result<T, String> {
        let runner = self.snapshot_runner()?;
        let (core_to_runner, runner_to_core) = self.node_bijection(&runner);
        read(&runner, self.plan(), &core_to_runner, &runner_to_core)
    }

    /// Build a read-only reference [`Runner`] synced to this engine's committed state and
    /// map `node` (and any returned ancestor node ids) between [`CoreEngine`] and the runner.
    pub fn read_style_snapshot<T>(
        &self,
        node: Node,
        read: impl FnOnce(
            &Runner<SnapshotSource>,
            &Plan,
            Node,
            &dyn Fn(Node) -> Node,
        ) -> Result<T, String>,
    ) -> Result<T, String> {
        let runner = self.snapshot_runner()?;
        let (core_to_runner, runner_to_core) = self.node_bijection(&runner);
        let mapped = *core_to_runner
            .get(&node)
            .ok_or_else(|| format!("no node {node} is mounted"))?;
        read(&runner, self.plan(), mapped, &|view| {
            runner_to_core.get(&view).copied().unwrap_or(view)
        })
    }

    fn snapshot_runner(&self) -> Result<Runner<SnapshotSource>, String> {
        let session = self
            .session
            .as_ref()
            .ok_or("open a URL before reading development facts")?;
        let mut carried = Carried::default();
        carried.now_ms = session.now();
        if let (Some(slot), Some((routes, value))) = (self.plan.router, session.route()) {
            if let Some(router) = routes.router(value) {
                carried.router =
                    Some((self.plan.str(self.plan.slot(slot).name).to_owned(), router));
            }
        }
        for (i, slot) in self.plan.slots.iter().enumerate() {
            if slot.owner.is_none() {
                if let Some(value) = session.slot(SlotsId(i as u32)) {
                    carried
                        .slots
                        .push((self.plan.str(slot.name).to_string(), value.clone()));
                }
            }
        }
        let failures: HashMap<String, String> = session.failed_resources().into_iter().collect();
        let mut resources = Vec::with_capacity(self.plan().resources.len());
        for r in &self.plan().resources {
            let name = self.plan().str(r.name);
            let source = self.plan().str(r.source);
            if let Some(msg) = failures.get(name) {
                resources.push(ResourceSnap::Failed(msg.clone()));
            } else if let Some(value) = session.resource_settled_value(name) {
                if r.args.len == 0 {
                    carried.resources.push((
                        name.to_owned(),
                        source.to_owned(),
                        Vec::new(),
                        value.clone(),
                    ));
                }
                resources.push(ResourceSnap::Ready(value.clone()));
            } else {
                resources.push(ResourceSnap::Pending);
            }
        }
        let vp = self.current_viewport();
        let viewport = exact_runner::Viewport {
            width: f64::from(vp.width),
            height: f64::from(vp.height),
            device_pixel_ratio: None,
            keyboard_height: 0.0,
            preferences: Default::default(),
            fold: Default::default(),
        };
        let kernel =
            exact_kernel::Kernel::new(Box::new(exact_kernel::MonospaceMeasurer::default()));
        let launch = if self.url.is_empty() { "/" } else { &self.url };
        let mut snap_plan = self.plan().clone();
        snap_plan.fetches.clear();
        Runner::boot_carrying(
            snap_plan,
            SnapshotSource { resources },
            kernel,
            &carried,
            viewport,
            launch,
        )
        .map_err(|e| format!("{e:?}"))
    }

    fn node_bijection(
        &self,
        runner: &Runner<SnapshotSource>,
    ) -> (HashMap<Node, Node>, HashMap<Node, Node>) {
        let Some(session) = self.session.as_ref() else {
            return (HashMap::new(), HashMap::new());
        };
        let core = session.core();
        let reader = session.reader();
        let mut core_entries: HashMap<(u32, Vec<String>), Vec<Node>> = HashMap::new();
        let mut stack: Vec<exact_core::SlotId> = self.sites.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if let Some((_, site)) = self.sites.site(core, id) {
                if site.declaration != exact_core_plan::lists::VIEW {
                    if let Some(node) = self.numbers.held(id).or_else(|| reader.number(id)) {
                        let keys = row_keys_for(core, id);
                        let orig = self
                            .origin
                            .as_ref()
                            .map_or(site.declaration, |o| o.node(site.declaration).0 .0);
                        core_entries.entry((orig, keys)).or_default().push(node);
                    }
                }
            }
            let order = reader.child_order(id);
            for i in (0..order.len()).rev() {
                if let Some(child) = order.get(i) {
                    stack.push(child);
                }
            }
        }
        let mut runner_entries: HashMap<(u32, Vec<String>), Vec<Node>> = HashMap::new();
        let mut by_view: HashMap<Node, (u32, Vec<String>)> = HashMap::new();
        for (view, site, steps) in runner.sites_all() {
            by_view.entry(view).or_insert_with(|| {
                let keys = steps
                    .iter()
                    .filter_map(|step| match step {
                        exact_runner::instance::InstanceStep::Row { key, .. } => {
                            let mut text = String::new();
                            exact_core_plan::untyped(key, &mut text);
                            Some(text)
                        }
                        exact_runner::instance::InstanceStep::Arm { .. } => None,
                    })
                    .collect();
                (site.0, keys)
            });
        }
        let kernel = runner.kernel();
        let mut rstack = kernel.roots();
        rstack.reverse();
        while let Some(view) = rstack.pop() {
            let Some(shown) = kernel.node(view) else {
                continue;
            };
            if let Some(key) = by_view.remove(&view) {
                runner_entries.entry(key).or_default().push(view);
            }
            rstack.extend(shown.children().into_iter().rev());
        }
        let mut core_to_runner = HashMap::new();
        let mut runner_to_core = HashMap::new();
        for (key, core_nodes) in core_entries {
            if let Some(runner_nodes) = runner_entries.get(&key) {
                for (c, r) in core_nodes.into_iter().zip(runner_nodes.iter().copied()) {
                    core_to_runner.insert(c, r);
                    runner_to_core.insert(r, c);
                }
            }
        }
        (core_to_runner, runner_to_core)
    }
}

fn row_keys_for(core: &exact_core::CoreSession, id: exact_core::SlotId) -> Vec<String> {
    let Some(row) = core.repeated_row(id) else {
        return Vec::new();
    };
    let Some(exact_core::keyed::Scalar::Utf8(address)) = row.fields().first() else {
        return Vec::new();
    };
    parse_core_row_keys(address).unwrap_or_default()
}

fn parse_core_row_keys(address: &str) -> Option<Vec<String>> {
    let (mut rest, mut keys) = (address, Vec::new());
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    while !rest.is_empty() {
        if let Some(position) = rest.strip_prefix('/') {
            let length = digits(position);
            if length == 0 {
                return None;
            }
            rest = &position[length..];
            continue;
        }
        let (length, identity) = rest.strip_prefix(':')?.split_once(':')?;
        let length: usize = length.parse().ok()?;
        let (identity, after) = (identity.get(..length)?, identity.get(length..)?);
        rest = after;
        if digits(identity) == identity.len() {
            continue;
        }
        keys.push(format_core_key(identity));
    }
    Some(keys)
}

fn format_core_key(identity: &str) -> String {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let stripped = identity
        .strip_prefix('d')
        .and_then(|n| n.split_once(':'))
        .and_then(|(num, key)| (!num.is_empty() && digits(num) == num.len()).then_some(key))
        .unwrap_or(identity);
    if let Some(text) = stripped.strip_prefix("s:") {
        serde_json::to_string(text).unwrap_or_else(|_| format!("{text:?}"))
    } else if let Some(num) = stripped.strip_prefix("n:") {
        if let Ok(n) = num.parse::<f64>() {
            format!("{}", exact_num::Shortest(if n == 0. { 0. } else { n }))
        } else {
            num.to_owned()
        }
    } else if let Some(flag) = stripped.strip_prefix("b:") {
        flag.to_owned()
    } else {
        stripped.to_owned()
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Replace only the design/theme publication of the running plan while preserving state
    /// and mounted node identities. Refuses any structural plan change.
    pub fn replace_design_plan(&mut self, bytes: &[u8]) -> Result<(), String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        let (shared, origin) = uses::expand(exact_core_plan::PlanRef::new(plan));
        let admitted = Admitted::<DATA, SELECT>::new(shared.clone(), self.links)?;
        let mut sites = publication::Sites::new(shared.clone(), admitted.used(), self.links)?;
        sites.roots = core::mem::take(&mut self.sites.roots);
        sites.back_guards = self.sites.back_guards;
        #[cfg(exact_canvas_images)]
        {
            sites.portable_symbols = self.sites.portable_symbols;
        }
        {
            let session = self.session.as_mut().ok_or("open the app before editing")?;
            session.replace_design_plan(shared.clone(), self.links, &sites.roots)?;
        }
        self.plan = shared;
        self.origin = origin;
        self.admitted = admitted;
        self.sites = sites;
        self.last = None;
        self.publication.changed(true);
        Ok(())
    }

    pub(super) fn edit_design_token(
        &mut self,
        name: String,
        value: String,
    ) -> Result<Answered, Verdict> {
        let Some(dev) = self.dev.as_ref() else {
            return Err(Verdict::AppRefused);
        };
        let entry = dev.directory.join("app.contract");
        let development = dev.locations.uses.is_some();
        let publish = |plan: Plan, map: SourceMap| -> Result<(), String> {
            let bytes = plan.encode();
            let (table_bytes, uses) = if map.captures_callers() {
                (
                    map.development_table_with_uses(&bytes, false)?,
                    Some(map.component_locations()?),
                )
            } else {
                (map.verification_table(&bytes)?, None)
            };
            let table = SourceMap::read_development_table(&table_bytes, &bytes)?;
            self.replace_design_plan(&bytes)?;
            if let Some(dev) = self.dev.as_mut() {
                dev.locations = Rc::new(Locations { table, uses });
            }
            Ok(())
        };
        let edit = if development {
            contract::forma_params::edit_design_token(&entry, &name, &value, publish)
        } else {
            contract::edit_design_token_for_verification(&entry, &name, &value, publish)
        }
        .map_err(|_| Verdict::AppRefused)?;
        Ok(Answered::Texts(edit.changed_lines()))
    }

    /// Observe whether any visible host node in `visible` evaluates `FailedResource`/
    /// `FailureResource` (for `resource`) or `FailedMutation`/`FailureMutation` (for `mutation`)
    /// while that target is currently failed.
    pub fn failure_read(
        &self,
        visible: &[u32],
        resource: Option<usize>,
        mutation: Option<usize>,
    ) -> Result<bool, String> {
        let Some(session) = self.session.as_ref() else {
            return Ok(false);
        };
        let reader = session.reader();
        let mut slots: Vec<_> = visible
            .iter()
            .filter_map(|&node| self.numbers.resolve(&reader, node))
            .collect();
        if slots.len() < visible.len() {
            let mut numbers = self.numbers.clone();
            let _ =
                self.sites
                    .project::<EDITS>(&session.style_reader(), &self.entries, &mut numbers);
            slots = visible
                .iter()
                .filter_map(|&node| numbers.resolve(&reader, node))
                .collect();
        }
        session.failure_read_target(&slots, resource, mutation)
    }

    /// Test-only helper for W1 seeded stamp-relation mutation: clears the acknowledged stamp.
    #[doc(hidden)]
    pub fn forget_input_stamp_for_test(&mut self) {
        #[cfg(not(exact_native))]
        self.scene.forget_input_stamp();
    }
}

/// State paths read by a subject, including the sources of its lexical bindings.
fn subject_reads(
    plan: &Plan,
    node: &ResolvedNode<'_, '_>,
    code: exact_plan::Code,
    scopes: &[EnclosingArm],
    frames: &[Vec<String>],
) -> Vec<String> {
    let caller_depth = scopes
        .iter()
        .take_while(|scope| scope.use_id.is_none())
        .count();
    let (mut out, mut seen, mut todo) =
        (BTreeSet::new(), BTreeSet::new(), vec![(code, frames.len())]);
    while let Some((code, depth)) = todo.pop() {
        let Ok(code) =
            exact_runner::vm::instructions(plan.code(code)).collect::<Result<Vec<_>, _>>()
        else {
            continue;
        };
        for i in code {
            let at = i.args[0] as usize;
            match i.op {
                Opcode::LoadSlot => {
                    out.extend(plan.slots.get(at).map(|s| plan.str(s.name).to_string()))
                }
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::ResourcePhase
                | Opcode::LoadResourceCurrent => {
                    out.extend(plan.resources.get(at).map(|r| plan.str(r.name).to_string()))
                }
                Opcode::PendingMutation
                | Opcode::FailedMutation
                | Opcode::FailureMutation
                | Opcode::MutationPhase
                | Opcode::MutationPhaseKeyed => {
                    out.extend(plan.mutations.get(at).map(|m| plan.str(m.name).to_string()))
                }
                Opcode::LoadDerive if seen.insert(at) => {
                    if let Some((_, code)) = node.argument(at as u32) {
                        todo.push((code, caller_depth));
                    } else if let Some(derive) = plan.derives.get(at) {
                        let owner = scopes
                            .iter()
                            .position(|scope| Some(scope.id) == derive.owner);
                        todo.push((derive.body, owner.map_or(0, |index| index + 1)));
                    }
                }
                Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound => {
                    if let Some(frame) = depth.checked_sub(at + 1).and_then(|i| frames.get(i)) {
                        out.extend(frame.iter().cloned());
                    }
                }
                _ => {}
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
#[path = "development_tests.rs"]
mod tests;
