//! Registration specializes the revision, saved records and geometry walk together.
use super::*;
use rigid::{Accepted, Change, HeightReceipt, RigidHeights, RigidSource, RigidTiles, TileReceipt};

pub trait SourceKind: Accepted + PartialEq + 'static {
    type Store: Records<Self>;
    const TILES: bool;
    const HEIGHTS: bool;
    fn revise_input(
        input: &Input<'_>,
        owner: Entity,
        was: Option<&Self>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<(Self, bool), Refusal>;
    fn settle_input(&self, input: &mut Input<'_>);
}
fn read<R: Accepted>(
    source: &dyn RigidSource<Receipt = R>,
    owner: Entity,
    was: Option<&R>,
    budget: &mut Budget,
    each: &mut dyn FnMut(Change),
) -> Result<(R, bool), Refusal> {
    let mut seen = was.cloned();
    let known = source.revise(&mut seen, budget, each)?;
    let receipt = seen
        .filter(|r| r.owner() == owner)
        .ok_or(SourceError::Provenance { owner })?;
    Ok((receipt, known))
}
impl SourceKind for TileReceipt {
    type Store = TileObstacles;
    const TILES: bool = true;
    const HEIGHTS: bool = false;
    fn revise_input(
        input: &Input<'_>,
        owner: Entity,
        was: Option<&Self>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<(Self, bool), Refusal> {
        match input {
            Input::TileSource(s) => read(*s, owner, was, budget, each),
            Input::Tiles {
                binding,
                motion,
                layer,
                edits,
                watch,
            } => read(
                &RigidTiles {
                    binding: *binding,
                    motion: *motion,
                    layer,
                    edits,
                    watch,
                },
                owner,
                was,
                budget,
                each,
            ),
            _ => Err(Refusal::Binding {
                owner,
                reason: "height source outside tile registration",
            }),
        }
    }
    fn settle_input(&self, input: &mut Input<'_>) {
        if let Input::Tiles { edits, .. } = input {
            edits.settle(self);
        }
    }
}
impl SourceKind for HeightReceipt {
    type Store = HeightObstacles;
    const TILES: bool = false;
    const HEIGHTS: bool = true;
    fn revise_input(
        input: &Input<'_>,
        owner: Entity,
        was: Option<&Self>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<(Self, bool), Refusal> {
        match input {
            Input::HeightSource(s) => read(*s, owner, was, budget, each),
            Input::Heights {
                binding,
                motion,
                heights,
            } => read(
                &RigidHeights {
                    binding: *binding,
                    motion: *motion,
                    heights,
                },
                owner,
                was,
                budget,
                each,
            ),
            _ => Err(Refusal::Binding {
                owner,
                reason: "tile source outside height registration",
            }),
        }
    }
    fn settle_input(&self, input: &mut Input<'_>) {
        if let Input::Heights { heights, .. } = input {
            heights.settle(self);
        }
    }
}
impl SourceKind for Receipt {
    type Store = Obstacles;
    const TILES: bool = true;
    const HEIGHTS: bool = true;
    fn revise_input(
        input: &Input<'_>,
        owner: Entity,
        was: Option<&Self>,
        budget: &mut Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<(Self, bool), Refusal> {
        match input {
            Input::Tiles { .. } | Input::TileSource(_) => {
                let prior = match was {
                    Some(Self::Tiles { receipt }) => Some(receipt),
                    _ => None,
                };
                TileReceipt::revise_input(input, owner, prior, budget, each)
                    .map(|(receipt, k)| (Self::Tiles { receipt }, k))
            }
            Input::Heights { .. } | Input::HeightSource(_) => {
                let prior = match was {
                    Some(Self::Heights { receipt }) => Some(receipt),
                    _ => None,
                };
                HeightReceipt::revise_input(input, owner, prior, budget, each)
                    .map(|(receipt, k)| (Self::Heights { receipt }, k))
            }
        }
    }
    fn settle_input(&self, input: &mut Input<'_>) {
        match self {
            Self::Tiles { receipt } => receipt.settle_input(input),
            Self::Heights { receipt } => receipt.settle_input(input),
        }
    }
}
