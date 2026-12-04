//! What an edit owes the next step (LLP 1188 D1, What an edit owes).

use exact_game_core::{Data, World};

/// The edits a tier's next step has not consumed: its capability's private
/// state, brought up to the world at every boundary, carried by a save, a
/// checkpoint and a fork, empty after every accepted step, and saved as no byte
/// while empty. Between accepted steps it only grows: each boundary adds what
/// the marks since owe, and the live step reads the same record a load does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Data)]
#[data(name = "exact.physics.owed")]
pub struct Owed {
    /// The next step owes a full rebuild with no wake even though the saved
    /// settings receipts name an accepted step.
    pub fresh: bool,
    /// The sorted indices the next step treats as edited: each is read again,
    /// woken and its quiet counter reset.
    #[data(owned)]
    pub edited: Vec<u32>,
    /// The sorted indices whose only write is a target: read again, woken only
    /// where the target prescribes motion.
    #[data(owned)]
    pub targeted: Vec<u32>,
}

/// The layout of the tier's saved records, as `saved-layouts.txt` states
/// it. A save of this layout carries no mark: its tier blob is empty or one
/// owed record, whose first field is a `bool` (byte 0 or 1). A save of a
/// later layout opens the blob with [`LAYOUT_MARK`] and its version as a `u32`.
pub const LAYOUT_VERSION: u32 = 1;
/// The first byte of a marked blob: never the first byte of an owed record.
pub const LAYOUT_MARK: u8 = 0xff;

/// How a save of an older marked layout is read: `read` takes the bytes
/// after the version and returns this layout's owed record.
pub struct LayoutMigration {
    pub from: u32,
    pub read:
        fn(&mut exact_game_core::data::Reader) -> Result<Owed, exact_game_core::data::DecodeError>,
}

/// Every layout this reader migrates from. A version it neither is nor
/// migrates from is refused by name, never read as this layout.
pub const MIGRATIONS: &[LayoutMigration] = &[];

/// Reads the tier's saved blob: empty, an unmarked owed record of this
/// layout, or a marked one read through its migration.
pub fn read_saved(
    r: &mut exact_game_core::data::Reader,
) -> Result<Owed, exact_game_core::data::DecodeError> {
    use exact_game_core::data::DecodeError;
    match r.rest().first() {
        None => Ok(Owed::default()),
        Some(&LAYOUT_MARK) => {
            let at = r.position();
            r.u8()?;
            let version = r.u32()?;
            let migration = MIGRATIONS.iter().find(|m| m.from == version);
            let unknown = DecodeError::Invalid {
                at,
                what: "a physics layout version this reader knows",
            };
            (migration.ok_or(unknown)?.read)(r)
        }
        Some(_) => Owed::decode(r),
    }
}

impl Owed {
    /// The bytes a checkpoint of this record retains.
    pub fn retained(&self) -> u64 {
        let ids = self.edited.len() + self.targeted.len();
        (std::mem::size_of::<Self>() + ids * std::mem::size_of::<u32>()) as u64
    }
}

/// A tier's capability, whose next step owes what marks show
/// ([`tier_capability!`] implements its `Capability` and boundary hook).
pub trait Tier: 'static {
    const NAME: &'static str;
    /// Whether every resource the tier's hook and step read is set. A world
    /// that has not initialised the tier owes nothing, and its step refuses.
    fn initialised(w: &World) -> bool;
    /// Takes in a record a load, a restore or a fork carried, once the world
    /// has accepted a step and the record owes no fresh rebuild.
    fn reopen(&mut self, w: &World, carried: Owed);
    /// Adds to the tier's carried edits what the marks owe now, and writes the
    /// result to `owed`.
    fn owe(&mut self, w: &World, owed: &mut Owed);
}

/// Whether each of the resources both tiers register, and the three named, is
/// set.
pub fn initialised<G, M, I>(w: &World) -> bool
where
    G: exact_game_core::Resource,
    M: exact_game_core::Resource,
    I: exact_game_core::Resource,
{
    use crate::*;
    w.try_resource::<Limits>().is_some()
        && w.try_resource::<PhysicsConfig>().is_some()
        && w.try_resource::<RebuildState>().is_some()
        && w.try_resource::<SolverDiagnostics>().is_some()
        && w.try_resource::<PublishedContacts>().is_some()
        && w.try_resource::<Impacts>().is_some()
        && w.try_resource::<TouchingSet>().is_some()
        && w.try_resource::<BaselineTouchingSet>().is_some()
        && w.try_resource::<G>().is_some()
        && w.try_resource::<M>().is_some()
        && w.try_resource::<I>().is_some()
}

/// Implements `Capability` for a [`Tier`] and its boundary hook
/// (`Registration::capability_with_boundary`): its checkpoint, save and fork
/// carry the owed record, which costs, allocates and writes nothing while
/// empty. A restore in this store keeps the derived index for mark repair at
/// the next boundary. A load or fork starts without an index.
#[macro_export]
macro_rules! tier_capability {
    ($tier:ty) => {
        impl $tier {
            /// What the tier owes its next step now.
            pub fn owed(&self) -> &$crate::Owed {
                &self.owed
            }
            /// A step in the edit that initialises a reopened tier, before its
            /// boundary has run: the world never accepted a step, owes nothing,
            /// and rebuilds with no wake, as a load of it does.
            fn settle_unopened(&mut self) {
                if std::mem::take(&mut self.reopened) {
                    self.invalidate();
                    self.owed = $crate::Owed::default();
                }
            }
            /// Drops every derived value: the next step rebuilds with no wake.
            fn invalidate(&mut self) {
                self.state.0 = Default::default();
                self.state.1.invalidate();
                self.last = Default::default();
            }
            fn boundary(capability: &mut dyn exact_game_core::Capability, w: &World) {
                let tier = capability.as_any_mut().downcast_mut::<$tier>();
                let tier = tier.expect("a tier's boundary hook is handed its own capability");
                // A resource once set stays set until a load or a restore.
                if !tier.initialised {
                    if !<$tier as $crate::Tier>::initialised(w) {
                        // A reopened world that has not initialised the tier
                        // keeps no index of the world it replaced.
                        if tier.reopened {
                            tier.invalidate();
                        }
                        return;
                    }
                    tier.initialised = true;
                }
                let mut owed = std::mem::take(&mut tier.owed);
                // A record owing a fresh rebuild, or a world that has accepted no
                // step, is left for the next step to rebuild. A world whose
                // physics resources were initialised again in place has
                // accepted no step either: it drops its index and owes what a
                // load of it owes.
                let accepted = w
                    .resource::<$crate::SolverDiagnostics>()
                    .accepted_settings
                    .is_some();
                let reset = std::mem::replace(&mut tier.accepted, accepted) && !accepted;
                if std::mem::take(&mut tier.reopened) {
                    if owed.fresh || !accepted {
                        tier.invalidate();
                    } else {
                        $crate::Tier::reopen(tier, w, std::mem::take(&mut owed));
                    }
                } else if reset {
                    tier.invalidate();
                }
                $crate::Tier::owe(tier, w, &mut owed);
                tier.owed = owed;
            }
        }
        impl exact_game_core::Capability for $tier {
            fn name(&self) -> &'static str {
                <$tier as $crate::Tier>::NAME
            }
            fn checkpoint(&self) -> Box<dyn std::any::Any> {
                match self.owed == $crate::Owed::default() {
                    true => Box::new(()),
                    false => Box::new(self.owed.clone()),
                }
            }
            fn checkpoint_cost(&self) -> exact_game_core::Cost {
                let empty = self.owed == $crate::Owed::default();
                exact_game_core::Cost::Bytes(if empty { 0 } else { self.owed.retained() })
            }
            fn restore(&mut self, checkpoint: &dyn std::any::Any) {
                let owed = match checkpoint.downcast_ref::<$crate::Owed>() {
                    Some(owed) => owed.clone(),
                    None => {
                        let empty = checkpoint.is::<()>();
                        assert!(empty, "a tier's checkpoint holds its owed record");
                        $crate::Owed::default()
                    }
                };
                self.last = Default::default();
                self.owed = owed;
                self.reopened = true;
                self.initialised = false;
            }
            fn save(&self, w: &mut exact_game_core::data::Writer) {
                if self.owed != $crate::Owed::default() {
                    exact_game_core::Data::encode(&self.owed, w);
                }
            }
            fn load(
                &mut self,
                r: &mut exact_game_core::data::Reader,
            ) -> Result<(), exact_game_core::data::DecodeError> {
                self.invalidate();
                self.owed = $crate::read_saved(r)?;
                self.reopened = true;
                self.initialised = false;
                Ok(())
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }
    };
}
