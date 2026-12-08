use exact_game_core::{
    Data, Game, Identity, InputEvent, Outbound, Owner, Read, Settings, Sim, Tick, ViewId,
};
use exact_game_data::OrderedMap;
use std::fmt;

pub const DEFAULT_MAX_STEP_BUDGET: u64 = 6_000;
pub const MAX_STOP_DEPTH: usize = 8;
pub const MAX_CHECKPOINTS: usize = 32;
pub const MAX_EVENTS_RETAINED: usize = 512;
pub const MAX_JSON_LINE_BYTES: usize = 65_536;
pub const MAX_JSON_DEPTH: usize = 32;
pub const MAX_GESTURE_ID_BYTES: usize = 128;
pub const MAX_RETIRED_GESTURES: usize = 64;
pub const MAX_LOOK_OWNERS_REPORTED: usize = 128;

/// Failure phase reported on JSONL error envelopes (`LLP 1214.000` D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorPhase {
    Parse,
    Validate,
    Execute,
}

impl ErrorPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parse => "parse",
            Self::Validate => "validate",
            Self::Execute => "execute",
        }
    }
}

/// Structured refusal returned by [`crate::PlaytestSession`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaytestError {
    InitFailed(String),
    BudgetExceeded { requested: u64, limit: u64 },
    InvalidStopCondition(String),
    NonFiniteInput(&'static str),
    InvalidScale(String),
    InvalidCoordinate(String),
    InputRefused(String),
    CheckpointLimitReached { limit: usize },
    UnknownCheckpoint(String),
    PausedWorldCannotExportDrive { tick: Tick },
    NoLookProvider,
    OwnerNotVisible(String),
    OwnerOccluded { occluders: Vec<(Owner, u64)> },
    GestureOwned { player: u8, owner: String },
    GestureRetired(String),
    InvalidGestureId(String),
    InvalidJson(String),
    LineTooLarge { bytes: usize, limit: usize },
}

impl PlaytestError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InitFailed(_) => "init_failed",
            Self::BudgetExceeded { .. } => "budget_exceeded",
            Self::InvalidStopCondition(_) => "invalid_stop_condition",
            Self::NonFiniteInput(_) => "non_finite_input",
            Self::InvalidScale(_) => "invalid_scale",
            Self::InvalidCoordinate(_) => "invalid_coordinate",
            Self::InputRefused(_) => "input_refused",
            Self::CheckpointLimitReached { .. } => "checkpoint_limit_reached",
            Self::UnknownCheckpoint(_) => "unknown_checkpoint",
            Self::PausedWorldCannotExportDrive { .. } => "paused_world_cannot_export_drive",
            Self::NoLookProvider => "no_look_provider",
            Self::OwnerNotVisible(_) => "owner_not_visible",
            Self::OwnerOccluded { .. } => "owner_occluded",
            Self::GestureOwned { .. } => "gesture_owned",
            Self::GestureRetired(_) => "gesture_retired",
            Self::InvalidGestureId(_) => "invalid_gesture_id",
            Self::InvalidJson(_) => "invalid_json",
            Self::LineTooLarge { .. } => "line_too_large",
        }
    }

    pub fn default_phase(&self) -> ErrorPhase {
        match self {
            Self::InvalidJson(_) | Self::LineTooLarge { .. } => ErrorPhase::Parse,
            Self::InitFailed(_) | Self::InputRefused(_) => ErrorPhase::Execute,
            Self::BudgetExceeded { .. }
            | Self::InvalidStopCondition(_)
            | Self::NonFiniteInput(_)
            | Self::InvalidScale(_)
            | Self::InvalidCoordinate(_)
            | Self::CheckpointLimitReached { .. }
            | Self::UnknownCheckpoint(_)
            | Self::PausedWorldCannotExportDrive { .. }
            | Self::NoLookProvider
            | Self::OwnerNotVisible(_)
            | Self::OwnerOccluded { .. }
            | Self::GestureOwned { .. }
            | Self::GestureRetired(_)
            | Self::InvalidGestureId(_) => ErrorPhase::Validate,
        }
    }
}

impl fmt::Display for PlaytestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InitFailed(m) => write!(f, "playtest session init failed: {m}"),
            Self::BudgetExceeded { requested, limit } => write!(
                f,
                "step budget {requested} is outside 1..={limit}; fix: pass a budget within 1..={limit}"
            ),
            Self::InvalidStopCondition(m) => write!(f, "invalid stop condition: {m}"),
            Self::NonFiniteInput(field) => write!(
                f,
                "non-finite input for {field}; fix: pass finite floating-point coordinates"
            ),
            Self::InvalidScale(m) => write!(f, "invalid view scale: {m}"),
            Self::InvalidCoordinate(m) => write!(f, "out-of-range coordinate: {m}"),
            Self::InputRefused(m) => write!(f, "simulation refused input: {m}"),
            Self::CheckpointLimitReached { limit } => write!(
                f,
                "checkpoint table is full ({limit} slots); fix: overwrite an existing name or increase max_checkpoints"
            ),
            Self::UnknownCheckpoint(name) => write!(
                f,
                "unknown checkpoint '{name}'; fix: save the checkpoint before restoring it"
            ),
            Self::PausedWorldCannotExportDrive { tick } => write!(
                f,
                "cannot export Drive while paused at tick {}; fix: resume the world before exporting",
                tick.0
            ),
            Self::NoLookProvider => write!(
                f,
                "no LookProvider attached; fix: attach a LookProvider via with_look_provider"
            ),
            Self::OwnerNotVisible(m) => write!(f, "target owner is not visible: {m}"),
            Self::OwnerOccluded { occluders } => write!(
                f,
                "target owner is occluded by {} covering owner(s); fix: clear or dismiss occluders first",
                occluders.len()
            ),
            Self::GestureOwned { player, owner } => write!(
                f,
                "player {player} has an active input gesture '{owner}'; fix: pass matching gesture_id or call reset_input"
            ),
            Self::GestureRetired(id) => write!(
                f,
                "gesture_id '{id}' is retired; fix: allocate a fresh gesture_id"
            ),
            Self::InvalidGestureId(m) => write!(
                f,
                "invalid gesture_id ({m}); fix: pass a non-empty string up to {MAX_GESTURE_ID_BYTES} bytes"
            ),
            Self::InvalidJson(m) => write!(f, "invalid JSON request: {m}"),
            Self::LineTooLarge { bytes, limit } => write!(
                f,
                "JSON request line is {bytes} bytes (limit {limit}); fix: send smaller requests"
            ),
        }
    }
}

/// Deterministic semantic fact value reported by a [`PlaytestAdapter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactValue {
    Bool(bool),
    Int(i64),
    /// Fixed-point 1/1000 unit (deterministic integer representation, no float drift).
    Milli(i64),
    Text(String),
}

/// Numeric comparison operator for [`StopOn::FactThreshold`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Eq,
    Ne,
    Ge,
    Gt,
}

impl Cmp {
    pub(crate) fn matches(self, lhs: i64, rhs: i64) -> bool {
        match self {
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
            Self::Ge => lhs >= rhs,
            Self::Gt => lhs > rhs,
        }
    }
}

/// Predicate halting [`crate::PlaytestSession::run_until`] on the exact matching tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopOn {
    /// Edge/interval predicate: run `n` ticks (`n >= 1`).
    Ticks(u64),
    /// Edge predicate: halt on the exact tick `name` is emitted.
    Event(String),
    /// Level predicate: checked before stepping at `start_tick` and after each tick.
    PausedIs(bool),
    /// Edge predicate: halt when `key` differs from its `start_tick` baseline.
    FactChanged(String),
    /// Level predicate: checked before stepping and after each tick; requires matching
    /// numeric variant (`Int` vs `Int` or `Milli` vs `Milli`).
    FactThreshold {
        key: String,
        cmp: Cmp,
        value: FactValue,
    },
    /// Disjunction evaluated in slice order (first match wins); non-empty, depth `<= MAX_STOP_DEPTH`.
    Any(Vec<StopOn>),
}

impl StopOn {
    pub fn validate(&self, max_budget: u64) -> Result<(), PlaytestError> {
        self.validate_depth(0, max_budget)
    }

    fn validate_depth(&self, depth: usize, max_budget: u64) -> Result<(), PlaytestError> {
        if depth > MAX_STOP_DEPTH {
            return Err(PlaytestError::InvalidStopCondition(format!(
                "StopOn nesting exceeds MAX_STOP_DEPTH ({MAX_STOP_DEPTH})"
            )));
        }
        match self {
            Self::Ticks(0) => Err(PlaytestError::InvalidStopCondition(
                "StopOn::Ticks(0) is refused; fix: pass ticks >= 1".into(),
            )),
            Self::Ticks(n) if *n > max_budget => Err(PlaytestError::BudgetExceeded {
                requested: *n,
                limit: max_budget,
            }),
            Self::FactThreshold { value, .. }
                if !matches!(value, FactValue::Int(_) | FactValue::Milli(_)) =>
            {
                Err(PlaytestError::InvalidStopCondition(
                    "FactThreshold requires FactValue::Int or FactValue::Milli".into(),
                ))
            }
            Self::Any(list) => {
                if list.is_empty() {
                    return Err(PlaytestError::InvalidStopCondition(
                        "StopOn::Any([]) is empty; fix: supply at least one predicate".into(),
                    ));
                }
                for item in list {
                    item.validate_depth(depth + 1, max_budget)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn needs_facts(&self) -> bool {
        match self {
            Self::FactChanged(_) | Self::FactThreshold { .. } => true,
            Self::Any(list) => list.iter().any(Self::needs_facts),
            _ => false,
        }
    }
}

/// Exact reason a `step` or `run_until` call halted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    CompletedSteps,
    Event {
        name: String,
        tick: Tick,
    },
    PausedBecame(bool),
    /// Simulation was paused before a required tick could advance (prevents spin-loop).
    Paused,
    FactChanged {
        key: String,
        before: Option<FactValue>,
        after: Option<FactValue>,
    },
    FactThreshold {
        key: String,
        value: FactValue,
    },
    BudgetReached {
        max_ticks: u64,
    },
}

/// Summary returned by [`crate::PlaytestSession::step`] and [`crate::PlaytestSession::run_until`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvanceOutcome {
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub ticks_run: u64,
    pub stopped_by: StopReason,
    pub world_hash: u64,
}

/// Bitmask selecting which observation channels to materialize on a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObserveMask(pub u32);

impl ObserveMask {
    pub const STATE: Self = Self(1 << 0);
    pub const FACTS: Self = Self(1 << 1);
    pub const FACTS_DELTA: Self = Self(1 << 2);
    pub const EVENTS: Self = Self(1 << 3);
    pub const LOOKS: Self = Self(1 << 4);
    pub const AUDIO: Self = Self(1 << 5);
    pub const SCREENSHOT: Self = Self(1 << 6);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether observing this mask mutates session state (drains events/audio or updates delta baseline).
    pub const fn is_destructive(self) -> bool {
        self.contains(Self::FACTS_DELTA)
            || self.contains(Self::EVENTS)
            || self.contains(Self::AUDIO)
    }
}

/// Summary returned by [`crate::PlaytestSession::reset_input`] (`LLP 1214.000` D1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetInputOutcome {
    pub canceled_pointers: usize,
    pub released_actions: usize,
    pub retired_gesture: Option<String>,
}

/// Grouped per-owner actionability derived from a [`LookSnapshot`] (`LLP 1214.000` D4).
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerActionability {
    pub owner: Owner,
    pub rect_px: [f32; 4],
    pub actionable: bool,
    pub action_point_px: Option<[f32; 2]>,
    pub occlusion_checked: bool,
    pub occluded: bool,
    pub occluded_by: Vec<(Owner, u64)>,
}

/// Optional filter limiting `LOOKS` output size for LLM context efficiency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LookFilter {
    pub owner: Option<Owner>,
    pub overlay_only: bool,
    pub max_entries: Option<usize>,
}

/// Plain-value look entry decoupled from `exact-game-render-core`.
#[derive(Clone, Debug, PartialEq)]
pub struct LookSummary {
    pub owner: Owner,
    pub rect_px: [f32; 4],
    pub depth: f32,
    pub overlay: bool,
    pub visible_pixels: Option<u64>,
    pub visible_point_px: Option<[f32; 2]>,
    pub occluded_by: Vec<(Owner, u64)>,
}

/// Plain-value look snapshot returned by an optional [`LookProvider`].
#[derive(Clone, Debug, PartialEq)]
pub struct LookSnapshot {
    pub view_size_px: [u32; 2],
    pub view_scale: f32,
    pub seen: Vec<LookSummary>,
    pub rejected: Vec<(Owner, String)>,
}

/// Plain-value audio summary decoupled from `exact-game-audio`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSummary {
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    pub clipped_samples: u64,
    pub silent: bool,
    pub dropped_voices: u64,
    pub late_commands: u64,
}

/// Per-key diff emitted when `ObserveMask::FACTS_DELTA` is requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactsDelta {
    pub since_tick: Option<Tick>,
    pub added: Vec<(String, FactValue)>,
    pub changed: Vec<(String, FactValue, FactValue)>,
    pub removed: Vec<String>,
}

/// One structured observation bundle returned by [`crate::PlaytestSession::observe`].
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub tick: Tick,
    pub paused: bool,
    pub world_hash: u64,
    pub total_ticks_run: u64,
    pub held_actions: Vec<(u8, String)>,
    pub active_gestures: Vec<(u8, String)>,
    pub active_pointers: Vec<(u8, u32)>,
    pub checkpoints: Vec<String>,
    pub facts: Option<Vec<(String, FactValue)>>,
    pub facts_delta: Option<FactsDelta>,
    pub events: Option<Vec<(Tick, String)>>,
    pub dropped_events: u64,
    pub looks: Option<LookSnapshot>,
    pub audio: Option<AudioSummary>,
    pub screenshot_png: Option<Vec<u8>>,
}

/// Optional game-specific semantic observer (default [`NoopAdapter`] works for any `Game`).
pub trait PlaytestAdapter<G: Game>: Clone {
    fn observe_facts(&self, _read: &Read<'_>, _out: &mut OrderedMap<String, FactValue>) {}
    fn tick_events(
        &mut self,
        _read: &Read<'_>,
        _tick: Tick,
        _outbound: &[Outbound],
        _out: &mut Vec<String>,
    ) {
    }

    /// Optional geometry-backed ID-pass scene builder for exact `pick_pixel(x, y)`
    /// (`LLP 1226.000 D2`, `LLP 1226.003 D1`).
    fn build_id_scene(
        &self,
        _read: &Read<'_>,
        _view: ViewId,
    ) -> Option<(
        exact_game_id_pass::IdScene,
        exact_game_id_pass::ProducerIdTable,
    )> {
        None
    }
}

/// Zero-boilerplate adapter working with any `G: Game`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopAdapter;

impl<G: Game> PlaytestAdapter<G> for NoopAdapter {}

/// Optional look/occlusion provider seam (keeps `render-core` and `id-pass` opt-in).
pub trait LookProvider {
    fn on_reset(&mut self, sim: &mut Sim, settings: &Settings);
    fn on_sync(&mut self, sim: &mut Sim, settings: &Settings);
    fn snapshot(&self, sim: &Sim, view: ViewId) -> Option<LookSnapshot>;
}

/// Optional offline audio probe seam (keeps `exact-game-audio` opt-in).
pub trait AudioProbe {
    fn drain_summary(&mut self) -> Option<AudioSummary>;
}

/// Optional PNG screenshot capture seam (keeps `wgpu` opt-in).
pub trait FrameCapture {
    fn capture_png(&mut self, sim: &Sim, view: ViewId) -> Result<Vec<u8>, String>;
}

/// Wire-compatible with `exact_game_scenario::DriveInput`.
#[derive(Clone, Debug, PartialEq, Data)]
pub struct RecordedInput {
    pub enqueue: Tick,
    pub event: InputEvent,
}

/// Wire-compatible with `exact_game_scenario::DrivePin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct RecordedPin {
    pub tick: Tick,
    pub input_cursor: u64,
}

/// Wire-compatible with `exact_game_scenario::Drive` (`exact_game_data::encode`).
#[derive(Clone, Debug, PartialEq, Data)]
pub struct RecordedDrive {
    #[data(owned)]
    pub arguments: Vec<u8>,
    pub seed: u64,
    pub identity: Identity,
    #[data(owned)]
    pub inputs: Vec<RecordedInput>,
    #[data(owned)]
    pub pins: Vec<RecordedPin>,
}
