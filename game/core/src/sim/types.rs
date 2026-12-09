use crate::data::{DecodeError, Shape};
use crate::{Data, Player, Tick};
use std::fmt;
use std::rc::Rc;

/// Structured per-column CoW copy amplification and sparse occupancy audit
/// (LLP 1183.020 P2).
#[derive(Clone, Debug, PartialEq)]
pub struct CopyAudit {
    pub columns: Vec<exact_game_store::ColumnStats>,
    pub findings: Vec<CopyFinding>,
}

/// Actionable storage-layout advisory emitted by [`crate::Sim::copy_audit`].
#[derive(Clone, Debug, PartialEq)]
pub enum CopyFinding {
    /// Scattered writes under held checkpoints copy significantly more bytes at
    /// 512 rows/page than measured for 64-row subpages; consider `.page_rows(64)`.
    HighCopyAmplification {
        component: &'static str,
        bytes_copied: u64,
        projected_64_row_bytes: u64,
        amplification: f32,
    },
    /// Rare component spread thinly across many allocated pages; consider
    /// storing in an `EntityMap<T>` resource (requires `T: Data + Copy`, trading
    /// away ECS queries, automatic despawn removal, per-row marks, and load-time
    /// entity liveness checks).
    SparseColumn {
        component: &'static str,
        live_rows: usize,
        allocated_pages: usize,
        occupancy: f32,
        row_bytes: usize,
    },
}

/// The digests of what a simulation reads beside its inputs (LLP 1183.000 F7): its
/// logic and its simulation content. The caller supplies them; a save carries them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct Identity {
    pub logic: u64,
    pub content: u64,
}

/// Registration metadata for checking a recording before constructing a world.
#[derive(Clone, Debug, PartialEq)]
pub struct Description {
    pub arguments: Shape,
    pub columns: Vec<(u64, Shape)>,
    pub resources: Vec<(u64, Shape)>,
    /// Content resource ids, in id order.
    pub content: Vec<u64>,
    pub input_shapes: Shape,
    pub chance: u64,
    pub tick_rate: u32,
}

/// One history of a simulation. A new simulation, a loaded save, an opened
/// checkpoint and a fork each begin one; a restore stays in its own.
#[derive(Clone)]
pub struct Lifetime(Rc<()>);

impl Lifetime {
    pub(super) fn new() -> Lifetime {
        Lifetime(Rc::new(()))
    }
}

impl PartialEq for Lifetime {
    fn eq(&self, other: &Lifetime) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Lifetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Lifetime")
    }
}

/// What a fork may spend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForkBudget {
    /// Ticks the fork may run.
    pub ticks: u64,
    /// Bytes its capabilities' checkpoints may copy.
    pub bytes: u64,
}

/// A fork was refused: its capabilities' checkpoints cost more bytes than its
/// budget, and this capability is the one that passed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkRefused {
    pub capability: &'static str,
    pub bytes: u64,
    pub budget: u64,
}

impl fmt::Display for ForkRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a fork would copy {} bytes of the capability `{}`, past its budget of {}; raise \
             `ForkBudget::bytes`, or fork a world without it",
            self.bytes, self.capability, self.budget
        )
    }
}

/// Why a simulation refused a call.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(all(target_arch = "wasm32", not(debug_assertions))), derive(Debug))]
pub enum Refused {
    /// A content edit refused its resource or source bytes.
    Content(crate::data::refusal::Fragment),
    /// Too many distinct actions are queued or buffered for a player.
    PressLimit { player: Player, action: String },
    /// An input names a tick that has already run.
    InputBeforeNow { at: Tick, now: Tick },
    /// A restore would go back to or before the confirmed tick.
    RestoreConfirmed { checkpoint: Tick, confirmed: Tick },
    /// A checkpoint of another history was given to `restore`.
    RestoreOtherHistory,
    /// The checkpoint was not captured under the active input recording.
    RestoreOtherRecording,
    /// A tick that has not run cannot be confirmed.
    ConfirmAhead { through: Tick, now: Tick },
    /// A delivery made for another history was given to `deliver`.
    DeliveryOtherHistory,
    /// An event of arguments holds bytes that are not the game's `Args`.
    Arguments(DecodeError),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(e) => crate::content::display(e, f),
            Self::PressLimit { player, action } => write!(f, "player {} action `{action}` exceeds 256 buffered actions; consume presses or bind fewer actions", player.0),
            Self::InputBeforeNow { at, now } => write!(
                f,
                "an input for tick {} cannot be admitted at tick {}: stamp it with a tick that \
                 has not run",
                at.0, now.0
            ),
            Self::RestoreConfirmed {
                checkpoint,
                confirmed,
            } => write!(
                f,
                "a checkpoint at tick {} is at or before the confirmed tick {}: what left the \
                 world then cannot be taken back; open the checkpoint as a new history",
                checkpoint.0, confirmed.0
            ),
            Self::RestoreOtherHistory => f.write_str(
                "the checkpoint belongs to another history: `open` it, or restore the \
                 simulation it was taken from",
            ),
            Self::RestoreOtherRecording => f.write_str(
                "the checkpoint belongs to another recording: finish or drop the recording first, \
                 or restore a checkpoint taken during it",
            ),
            Self::ConfirmAhead { through, now } => write!(
                f,
                "tick {} has not run (the next is {}), so it cannot be confirmed",
                through.0, now.0
            ),
            Self::DeliveryOtherHistory => f.write_str(
                "the delivery was made for another history: make one with `Delivery::new` for \
                 this simulation's lifetime",
            ),
            Self::Arguments(error) => write!(
                f,
                "an event of arguments does not decode as the game's `Args` ({error}): queue \
                 the bytes `data::encode` gives for a value of that type, or call `set_args`"
            ),
        }
    }
}

impl std::error::Error for Refused {}
