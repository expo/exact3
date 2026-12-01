//! The rigid tier with tile and height obstacles.
use super::{Registration, StepReport, World};
pub use exact_game_physics_sources::*;

/// Register the tier and the saved obstacle rows for a game using sources.
pub fn register(r: Registration) -> Registration {
    if super::SOURCE_PLANAR {
        register_kind::<rigid::TileReceipt>(r)
    } else {
        install::<Receipt>(r)
    }
}

/// A receipt kind supported by this rigid tier.
pub trait Kind: SourceKind {}
impl Kind for rigid::TileReceipt {}

/// Register tile layers alone.
pub fn register_tiles(r: Registration) -> Registration {
    register_kind::<rigid::TileReceipt>(r)
}
/// Register the codec and collision step for one supported receipt kind.
pub fn register_kind<R: Kind>(r: Registration) -> Registration {
    install::<R>(r)
}

fn install<R: SourceKind>(r: Registration) -> Registration {
    R::Store::register(super::register(r)).capability(None, |_| {
        Box::new(Kernel {
            step: step_kind::<R>,
            #[cfg(test)]
            fault: None,
        })
    })
}

/// Step the rigid world with the complete set of sources for this tick.
/// Omission removes an earlier source and releases its supports. Concrete
/// inputs settle their writes at commit. A shared producer settles once all
/// its consumers have accepted, using its registered receipt store.
/// A refusal preserves the world, the input records and the caller's budget.
pub fn step(
    w: &mut World,
    inputs: &mut [Input<'_>],
    budget: &mut Budget,
) -> Result<StepReport, Refusal> {
    (w.capability::<Kernel>().step)(w, inputs, budget)
}
fn step_kind<R: SourceKind>(
    w: &mut World,
    inputs: &mut [Input<'_>],
    budget: &mut Budget,
) -> Result<StepReport, Refusal> {
    let mut attempt = Attempt::<R>::revise(w, inputs, *budget, super::SOURCE_PLANAR, |w, b, m| {
        check_binding(w, b, m, super::SOURCE_PLANAR, |e| {
            w.get::<super::authored::Rigid>(e).map(|r| r.motion_kind)
        })
    })?;
    let mut terrain = super::contact_world::Terrain::new(&mut attempt);
    let result = super::source_geometry::run(w, &mut terrain)
        .map_err(|e| terrain.error.unwrap_or(Refusal::Physics(e)))?;
    attempt.commit(w, inputs, budget);
    Ok(result)
}

type SourceStep = fn(&mut World, &mut [Input<'_>], &mut Budget) -> Result<StepReport, Refusal>;
struct Kernel {
    step: SourceStep,
    #[cfg(test)]
    fault: Option<mutations::Fault>,
}
impl exact_game_core::Capability for Kernel {
    fn name(&self) -> &'static str {
        "rigid sources"
    }
    fn checkpoint_cost(&self) -> exact_game_core::Cost {
        exact_game_core::Cost::Bytes(0)
    }
    fn checkpoint(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    fn restore(&mut self, _: &dyn std::any::Any) {}
    fn save(&self, _: &mut exact_game_data::Writer) {}
    fn load(
        &mut self,
        _: &mut exact_game_data::Reader,
    ) -> Result<(), exact_game_data::DecodeError> {
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/terrain/mutations.rs"]
pub(crate) mod mutations;
