//! Saved inputs a game lends to the source step of either rigid tier.
//! Install the obstacle store with its matching step through the rigid tier.
//! A stand-alone registration of the records cannot step a world.
//! ```compile_fail,E0432
//! use exact_game_physics_sources::register_records;
//! ```
#![forbid(unsafe_code)]
use exact_game_core::Entity;
use exact_game_physics_core::StepError;
pub use exact_game_rigid_source as rigid;
pub use exact_game_tiles as tiles;
pub use rigid::{Binding, Budget, Heights, SourceError, SourceMotion, TileEdits, TileWatch};
use tiles::Layer;

/// Each input belongs to one collider. A tile watch has observed the layer
/// and its saved write record at the game boundary before this call.
pub enum Input<'a> {
    /// A game sharing a write record between consumers settles it against
    /// the accepted receipt after all of them have accepted.
    TileSource(&'a dyn rigid::RigidSource<Receipt = rigid::TileReceipt>),
    HeightSource(&'a dyn rigid::RigidSource<Receipt = rigid::HeightReceipt>),
    Tiles {
        binding: Binding,
        motion: SourceMotion,
        layer: &'a Layer,
        edits: &'a mut TileEdits,
        watch: &'a TileWatch,
    },
    Heights {
        binding: Binding,
        motion: SourceMotion,
        heights: &'a mut Heights,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Source(SourceError),
    Physics(StepError),
    Binding { owner: Entity, reason: &'static str },
    Domain { owner: Entity },
    PatchSlots { owner: Entity },
    Embedded { owner: Entity, body: Entity },
}
impl From<SourceError> for Refusal {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}
impl From<StepError> for Refusal {
    fn from(e: StepError) -> Self {
        Self::Physics(e)
    }
}

mod saved;
pub use saved::{HeightObstacles, Kept, LastBinding, Obstacles, Receipt, Records, TileObstacles};
mod kind;
pub use kind::SourceKind;

mod slots;
pub use slots::{Names, Slots};

mod revise;
pub use revise::{binding as check_binding, Attempt, Revision};

mod windows;
pub use windows::{at_end, union, windows};

mod selection;
pub use selection::{FaceQuery, Faces, MaterialPiece, MaterialShape, Scratch, Triangle};
