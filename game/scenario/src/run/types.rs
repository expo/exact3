use exact_game_core::{Entity, InputKind, Owner, Player, PointerPhase, Read};
use exact_game_render_core::Seen;
use std::fmt;

/// A condition's answer and the value useful when a wait misses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionValue {
    pub holds: bool,
    pub seen: String,
}
impl ConditionValue {
    pub fn new(holds: bool, seen: impl Into<String>) -> Self {
        Self {
            holds,
            seen: seen.into(),
        }
    }
}
/// A named, read-only Rust observation of a world. The callback receives no
/// writer, so an expectation cannot advance or edit its simulation.
///
/// ```compile_fail,E0308
/// use exact_game_core::World;
/// use exact_game_scenario::{Condition, ConditionValue};
///
/// fn writes(_: &mut World) -> ConditionValue {
///     ConditionValue::new(true, "edited")
/// }
/// let _ = Condition::new("writer", writes);
/// ```
#[derive(Clone)]
pub struct Condition {
    name: String,
    check: fn(&Read<'_>) -> ConditionValue,
}
impl Condition {
    pub fn new(name: impl Into<String>, check: fn(&Read<'_>) -> ConditionValue) -> Self {
        Self {
            name: name.into(),
            check,
        }
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn evaluate(&self, world: &Read<'_>) -> ConditionValue {
        (self.check)(world)
    }
}
/// Which journal entries an expectation sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalRange {
    SinceLastStep,
    SinceTicks(u64),
}
impl fmt::Display for JournalRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SinceLastStep => f.write_str("since the last step"),
            Self::SinceTicks(ticks) => write!(f, "since {ticks} ticks"),
        }
    }
}
/// A counter a budget checks per tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetKind {
    RowsWritten,
    RowsPropagated,
    PagesCopied,
    BytesUploaded,
}
impl fmt::Display for BudgetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RowsWritten => "rows written",
            Self::RowsPropagated => "rows propagated",
            Self::PagesCopied => "pages copied",
            Self::BytesUploaded => "bytes uploaded",
        })
    }
}
/// A per-tick counted ceiling over the preceding drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub kind: BudgetKind,
    pub at_most: u64,
}
/// A look owner. An instance owner may be retained from an earlier look report.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LookTarget {
    Entity(Entity),
    Instance { scope: (u32, u32), key: Vec<u8> },
}
impl LookTarget {
    pub fn instance(scope: (u32, u32), key: impl Into<Vec<u8>>) -> Self {
        Self::Instance {
            scope,
            key: key.into(),
        }
    }
    pub fn instance_parts(&self) -> Option<((u32, u32), &[u8])> {
        match self {
            Self::Entity(_) => None,
            Self::Instance { scope, key } => Some((*scope, key)),
        }
    }
    pub(super) fn matches(&self, seen: &Seen) -> bool {
        match self {
            Self::Entity(entity) => seen.owner == Owner::Entity(*entity),
            Self::Instance { .. } => false,
        }
    }
}
impl fmt::Display for LookTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entity(entity) => write!(f, "entity {entity}"),
            Self::Instance { scope, key } => write!(
                f,
                "instance scope {}:{} key {}",
                scope.0,
                scope.1,
                key.iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            ),
        }
    }
}
/// What the hostless look stage must establish.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub target: LookTarget,
    pub view: u32,
    pub inside_view: bool,
    pub inside_safe_area: bool,
    pub at_least_points: Option<[f32; 2]>,
}
impl Look {
    pub fn entity(entity: Entity, view: u32) -> Self {
        Self {
            target: LookTarget::Entity(entity),
            view,
            inside_view: false,
            inside_safe_area: false,
            at_least_points: None,
        }
    }
    pub fn inside_view(mut self) -> Self {
        self.inside_view = true;
        self
    }
    pub fn inside_safe_area(mut self) -> Self {
        self.inside_safe_area = true;
        self
    }
    pub fn at_least(mut self, width: f32, height: f32) -> Self {
        self.at_least_points = Some([width, height]);
        self
    }
}
/// Recorded values for a deterministic point. An absent value is recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pin {
    pub world: Option<u64>,
    pub emitted: Option<u64>,
    /// A save of the expected state, used only to explain a moved world pin.
    pub state: Option<Vec<u8>>,
}
/// One input admitted at an offset within a rollback/resimulation step.
#[derive(Clone, Debug, PartialEq)]
pub struct RollbackInput {
    pub after: u64,
    pub player: Player,
    pub kind: InputKind,
}
impl RollbackInput {
    pub fn new(after: u64, player: Player, kind: InputKind) -> Self {
        Self {
            after,
            player,
            kind,
        }
    }
}
/// A drive. It never contains an assertion.
#[derive(Clone)]
#[non_exhaustive]
pub enum Step {
    Press {
        player: Player,
        action: String,
    },
    Release {
        player: Player,
        action: String,
    },
    Hold {
        player: Player,
        action: String,
        ticks: u64,
    },
    Pointer {
        player: Player,
        view: u32,
        phase: PointerPhase,
        point: [f32; 2],
    },
    Message {
        player: Player,
        topic: String,
        payload: Vec<u8>,
    },
    Axis {
        player: Player,
        name: String,
        value: [f32; 2],
    },
    Advance(u64),
    Wait {
        condition: Condition,
        at_most: u64,
    },
    CheckpointRestore {
        ticks: u64,
    },
    Rollback {
        ticks: u64,
        inputs: Vec<RollbackInput>,
    },
    SaveLoad,
    RecordReplay,
}
/// Retained mutations used by the scenario acceptance checks.
#[cfg(debug_assertions)]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScenarioFault {
    ObserveLoadedHistory,
    DropKeptView,
    RecordAfterInitialDelivery,
    DoubleFirstCueDropSecond,
    SkipRollbackInput,
    AdvanceReplacementOnSecondLoad,
    IgnoreLoadedWaitOutcome,
    VaguePauseRefusal,
    RollbackCapacityUnchecked,
}
/// An observation. Evaluation never advances the simulation.
#[derive(Clone)]
#[non_exhaustive]
pub enum Expect {
    World(Condition),
    Cue {
        kind: String,
        source: Option<Entity>,
        count: usize,
        range: JournalRange,
    },
    Message {
        topic: String,
        count: usize,
        range: JournalRange,
    },
    Look(Look),
    Budget(Budget),
    Pin(Pin),
}
/// One ordered scenario line.
#[derive(Clone)]
pub enum Line {
    Step(Step),
    Expect(Expect),
}
impl Step {
    pub fn press(player: Player, action: impl Into<String>) -> Self {
        let action = action.into();
        Self::Press { player, action }
    }
    pub fn release(player: Player, action: impl Into<String>) -> Self {
        let action = action.into();
        Self::Release { player, action }
    }
    pub fn hold(player: Player, action: impl Into<String>, ticks: u64) -> Self {
        let action = action.into();
        Self::Hold {
            player,
            action,
            ticks,
        }
    }
    pub fn pointer(player: Player, view: u32, phase: PointerPhase, point: [f32; 2]) -> Self {
        Self::Pointer {
            player,
            view,
            phase,
            point,
        }
    }
    pub fn message(player: Player, topic: impl Into<String>, payload: Vec<u8>) -> Self {
        let topic = topic.into();
        Self::Message {
            player,
            topic,
            payload,
        }
    }
    /// Sets an axis and runs one tick; the axis holds its value until another
    /// step sets it.
    pub fn axis(player: Player, name: impl Into<String>, value: [f32; 2]) -> Self {
        let name = name.into();
        Self::Axis {
            player,
            name,
            value,
        }
    }
    pub fn advance(ticks: u64) -> Self {
        Self::Advance(ticks)
    }
    pub fn wait(condition: Condition, at_most: u64) -> Self {
        Self::Wait { condition, at_most }
    }
    pub fn checkpoint_restore(ticks: u64) -> Self {
        Self::CheckpointRestore { ticks }
    }
    pub fn rollback(ticks: u64) -> Self {
        Self::Rollback {
            ticks,
            inputs: Vec::new(),
        }
    }
    pub fn rollback_with(ticks: u64, inputs: Vec<RollbackInput>) -> Self {
        Self::Rollback { ticks, inputs }
    }
    pub fn save_load() -> Self {
        Self::SaveLoad
    }
    pub fn record_replay() -> Self {
        Self::RecordReplay
    }
    pub(super) fn action(&self) -> Option<(Player, &str)> {
        match self {
            Self::Press { player, action }
            | Self::Release { player, action }
            | Self::Hold { player, action, .. } => Some((*player, action)),
            _ => None,
        }
    }
    fn text(&self) -> String {
        match self {
            Self::Press { player, action } => format!("press p{} `{action}`", player.0),
            Self::Release { player, action } => format!("release p{} `{action}`", player.0),
            Self::Hold {
                player,
                action,
                ticks,
            } => format!("hold p{} `{action}` for {ticks} ticks", player.0),
            Self::Pointer {
                player,
                view,
                phase,
                point,
            } => format!(
                "pointer {phase:?} p{} view {view} at {},{}",
                player.0, point[0], point[1]
            ),
            Self::Message { player, topic, .. } => {
                format!("send `{topic}` to p{}", player.0)
            }
            Self::Axis {
                player,
                name,
                value,
            } => format!("axis p{} `{name}` to {},{}", player.0, value[0], value[1]),
            Self::Advance(ticks) => format!("advance {ticks} ticks"),
            Self::Wait { condition, at_most } => {
                format!("wait `{}` within {at_most} ticks", condition.name())
            }
            Self::CheckpointRestore { ticks } => {
                format!("checkpoint, run {ticks}, restore, run {ticks}")
            }
            Self::Rollback { ticks, inputs } => format!(
                "checkpoint, run {ticks} with {} dated inputs, restore, run {ticks}",
                inputs.len()
            ),
            Self::SaveLoad => "save and load".to_owned(),
            Self::RecordReplay => "record and replay".to_owned(),
        }
    }
}
impl Expect {
    pub fn world(condition: Condition) -> Self {
        Self::World(condition)
    }
    pub fn cue(
        kind: impl Into<String>,
        source: Option<Entity>,
        count: usize,
        range: JournalRange,
    ) -> Self {
        let kind = kind.into();
        Self::Cue {
            kind,
            source,
            count,
            range,
        }
    }
    pub fn message(topic: impl Into<String>, count: usize, range: JournalRange) -> Self {
        let topic = topic.into();
        Self::Message {
            topic,
            count,
            range,
        }
    }
    pub fn look(look: Look) -> Self {
        Self::Look(look)
    }
    pub fn budget(budget: Budget) -> Self {
        Self::Budget(budget)
    }
    pub fn pin(pin: Pin) -> Self {
        Self::Pin(pin)
    }
    fn text(&self) -> String {
        match self {
            Self::World(condition) => format!("expect world `{}`", condition.name()),
            Self::Cue {
                kind,
                source,
                count,
                range,
            } => format!(
                "expect cue `{kind}`{} {range} exactly {count}",
                source.map_or(String::new(), |entity| format!(" from entity {entity}"))
            ),
            Self::Message {
                topic,
                count,
                range,
            } => format!("expect message `{topic}` {range} exactly {count}"),
            Self::Look(look) => format!("expect look {} in view {}", look.target, look.view),
            Self::Budget(budget) => {
                format!(
                    "expect budget {} <= {} per tick",
                    budget.kind, budget.at_most
                )
            }
            Self::Pin(_) => "pin".to_owned(),
        }
    }
}
impl Line {
    pub(super) fn text(&self) -> String {
        match self {
            Self::Step(step) => step.text(),
            Self::Expect(expect) => expect.text(),
        }
    }
}
