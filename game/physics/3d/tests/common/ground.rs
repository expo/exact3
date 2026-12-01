#[path = "mod.rs"]
mod common;
pub(crate) use common::*;
pub(crate) type SavedGround = sources::Obstacles;
pub(crate) type Metas = ManifoldMetas3D;
pub(crate) type Speed = Velocity3D;
pub(crate) fn tile_receipt(saved: &SavedGround, owner: Entity) -> &sources::rigid::TileReceipt {
    let sources::Receipt::Tiles { receipt } = saved.receipt(owner).unwrap() else {
        unreachable!()
    };
    receipt
}
