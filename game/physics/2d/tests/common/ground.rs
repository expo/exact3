#[path = "mod.rs"]
mod common;
pub(crate) use common::*;
pub(crate) type SavedGround = sources::TileObstacles;
pub(crate) type Metas = ManifoldMetas2D;
pub(crate) type Speed = Velocity2D;
pub(crate) fn tile_receipt(saved: &SavedGround, owner: Entity) -> &sources::rigid::TileReceipt {
    saved.receipt(owner).unwrap()
}
