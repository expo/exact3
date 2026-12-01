//! Receipt revision and publication bracket the tier's ordinary commit.
use super::*;
use exact_game_core::{math::Pose, Entity, World};
use rigid::{Charge, Endpoint, Window};

impl Input<'_> {
    pub fn binding(&self) -> Binding {
        match self {
            Self::TileSource(s) => s.binding(),
            Self::HeightSource(s) => s.binding(),
            Self::Tiles { binding, .. } | Self::Heights { binding, .. } => *binding,
        }
    }
    pub fn motion(&self) -> SourceMotion {
        match self {
            Self::TileSource(s) => s.motion(),
            Self::HeightSource(s) => s.motion(),
            Self::Tiles { motion, .. } | Self::Heights { motion, .. } => *motion,
        }
    }
}

/// Work owed to geometry and contacts by one revision.
pub struct Changed {
    pub wake: bool,
    pub bounds: [Option<(Window, [Option<u32>; 6])>; 2],
}
pub struct Revision<R = Receipt> {
    pub kept: Kept<R>,
    pub previous: Option<(Option<Window>, SourceMotion, LastBinding)>,
    pub changes: Vec<Changed>,
    pub replaced: bool,
    pub material_changed: bool,
    pub names: Names,
    input: usize,
}

pub struct Attempt<R = Receipt> {
    pub revisions: Vec<Revision<R>>,
    pub removed: Vec<Kept<R>>,
    pub budget: Budget,
    pub dirty: bool,
}
impl<R: SourceKind> Attempt<R> {
    pub fn revise(
        w: &World,
        inputs: &[Input<'_>],
        budget: Budget,
        planar: bool,
        validate: impl Fn(&World, Binding, SourceMotion) -> Result<(), Refusal>,
    ) -> Result<Self, Refusal> {
        let mut budget = budget;
        let old = w.try_resource::<R::Store>();
        let was = old.as_deref().map_or(&[][..], R::Store::entries);
        let limits = w
            .try_resource::<exact_game_physics_core::Limits>()
            .ok_or(StepError::Invalid("physics resources not set"))?;
        let mut staged = limits.scratch_bytes(0, inputs.len() as u64, 256)?;
        let mut order: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(idx, input)| {
                let binding = input.binding();
                let previous = was
                    .binary_search_by_key(&binding.collider, |k| k.binding.collider)
                    .ok()
                    .map(|i| &was[i]);
                (idx, binding, input.motion(), previous)
            })
            .collect();
        order.sort_unstable_by_key(|(_, b, _, _)| b.collider);
        let mut prior = None;
        for &(_, binding, motion, previous) in &order {
            let owner = binding.collider;
            if prior == Some(owner) {
                return Err(Refusal::Binding {
                    owner,
                    reason: "duplicate source collider",
                });
            }
            prior = Some(owner);
            motion.check(owner)?;
            validate(w, binding, motion)?;
            if previous
                .filter(|k| k.binding.root == binding.root)
                .is_some_and(|k| {
                    motion.placement(Endpoint::Start) != k.motion.placement(Endpoint::End)
                })
            {
                return Err(Refusal::Binding {
                    owner,
                    reason: "source start differs from its accepted end",
                });
            }
        }
        let mut dirty = was.len() != order.len();
        let mut revisions = Vec::with_capacity(order.len());
        for (idx, binding, motion, previous) in order {
            let owner = binding.collider;
            let input = &inputs[idx];
            if planar && matches!(input, Input::Heights { .. } | Input::HeightSource(_)) {
                return Err(SourceError::PlanarSection { owner }.into());
            }
            let (mut changes, visits) = (Vec::new(), budget.used(Charge::Visits));
            let mut used = staged;
            let mut refused = None;
            let (mut receipt, known) = R::revise_input(
                input,
                owner,
                previous.map(|p| &p.receipt),
                &mut budget,
                &mut |change| {
                    if refused.is_none() {
                        match limits.scratch_bytes(used, 1, 1024) {
                            Ok(n) => {
                                used = n;
                                changes.push(change);
                            }
                            Err(e) => refused = Some(e),
                        }
                    }
                },
            )?;
            if let Some(e) = refused {
                return Err(e.into());
            }
            // Old and new parts are borrowed only during this revision.
            // Their bounds and stale slots remain staged through the solve.
            staged = limits.scratch_bytes(staged, changes.len() as u64, 256)?;
            if planar {
                receipt.planar()?;
            }
            if receipt
                .extent()
                .is_some_and(|b| !within(b.min, 1048576.) || !within(b.max, 1048576.))
            {
                return Err(Refusal::Domain { owner });
            }
            let saved = binding.into();
            let replaced = !known || previous.is_none_or(|k| k.binding.root != binding.root);
            let material_changed = !replaced && previous.is_some_and(|k| k.binding != saved);
            let mut slots = Slots::default();
            if let Some(p) = previous.filter(|_| !replaced) {
                slots = p.slots.clone();
                if visits == budget.used(Charge::Visits) {
                    // The save and live receipt need not share an allocation after a load.
                    receipt = p.receipt.clone();
                }
            }
            dirty |= replaced
                || material_changed
                || previous.is_none_or(|k| k.motion != motion)
                || visits != budget.used(Charge::Visits);
            let stale = changes
                .iter()
                .map(|c| {
                    let wake = c.moved() == rigid::Moved::Shape;
                    let parts = [&c.old, &c.new];
                    let patches = parts.map(|g| g.as_ref().map_or([None; 6], Slots::patches));
                    let bounds = std::array::from_fn(|i| {
                        parts[i].as_ref().map(|g| {
                            let stale = patches[i].map(|p| {
                                p.filter(|p| wake || !patches[1 - i].contains(&Some(*p)))
                                    .and_then(|p| slots.get(p))
                            });
                            (g.bounds(), stale)
                        })
                    });
                    Changed { wake, bounds }
                })
                .collect();
            revisions.push(Revision {
                material_changed,
                names: Names::default(),
                kept: Kept {
                    receipt,
                    binding: saved,
                    motion,
                    slots,
                },
                previous: previous.map(|k| (k.receipt.extent(), k.motion, k.binding)),
                changes: stale,
                replaced,
                input: idx,
            });
        }
        let removed = was
            .iter()
            .filter(|k| {
                revisions
                    .binary_search_by_key(&k.binding.collider, |r| r.kept.binding.collider)
                    .is_err()
            })
            .cloned()
            .collect();
        Ok(Self {
            revisions,
            removed,
            budget,
            dirty,
        })
    }
    pub fn commit(self, w: &mut World, inputs: &mut [Input<'_>], budget: &mut Budget) {
        let keep = self.dirty || w.try_resource::<R::Store>().is_none();
        let mut sources = Vec::new();
        for r in self.revisions {
            r.kept.receipt.settle_input(&mut inputs[r.input]);
            if keep {
                sources.push(r.kept);
            }
        }
        if keep {
            w.insert_resource(R::Store::new(sources));
        }
        *budget = self.budget;
    }
}
fn within(v: exact_game_core::math::Vec3, b: f32) -> bool {
    [v.x, v.y, v.z]
        .into_iter()
        .all(|v| v.is_finite() && v.abs() <= b)
}
/// Check the declared frames against saved body rows. A jump's root has
/// already been placed at its destination and has no path to integrate.
pub fn binding(
    w: &World,
    b: Binding,
    m: SourceMotion,
    planar: bool,
    kind: impl Fn(Entity) -> Option<u8>,
) -> Result<(), Refusal> {
    use exact_game_collide::Collider;
    use exact_game_core::{math::Vec3, Transform};
    use exact_game_physics_core::{KinematicTarget, MotionKind};
    let owner = b.collider;
    let refuse = |reason| Refusal::Binding { owner, reason };
    if !w.alive(owner) {
        return Err(refuse("source collider is not live"));
    }
    if !b.friction.is_finite() || b.friction < 0. || !(0.0..=1.).contains(&b.restitution) {
        return Err(refuse("source material"));
    }
    if w.get::<Collider>(owner)
        .is_some_and(|c| c.offset != Vec3::ZERO || c.sensor)
    {
        return Err(refuse("offset or sensor source collider"));
    }
    for pose in [Endpoint::Start, Endpoint::End]
        .into_iter()
        .filter_map(|e| m.placement(e))
    {
        if !within(pose.translation, 2097152.) {
            return Err(Refusal::Domain { owner });
        }
        if planar && (pose.rotation.x != 0. || pose.rotation.y != 0.) {
            return Err(refuse("nonplanar source placement"));
        }
    }
    let root = b.root.unwrap_or(owner);
    if !w.alive(root) || w.parent(root).is_some() {
        return Err(refuse("source root is not a live root"));
    }
    let current = w.get::<Transform>(root).map_or(Pose::IDENTITY, |p| p.0);
    if root != owner {
        let mut at = owner;
        while at != root {
            if kind(at).is_some()
                || w.get::<Transform>(at)
                    .is_some_and(|p| p.0 != Pose::IDENTITY)
            {
                return Err(refuse("offset source in its root"));
            }
            at = w
                .parent(at)
                .ok_or_else(|| refuse("source is outside its root"))?;
        }
    }
    let target = w
        .get::<KinematicTarget>(root)
        .and_then(|t| (t.active != 0).then_some(t.pose));
    match (b.root, m) {
        (None, SourceMotion::Fixed)
            if kind(root).unwrap_or(0) == MotionKind::STATIC
                && current == Pose::IDENTITY
                && target.is_none() =>
        {
            Ok(())
        }
        (
            Some(_),
            SourceMotion::Advance {
                previous,
                current: next,
            },
        ) if kind(root) == Some(MotionKind::KINEMATIC)
            && current == previous
            && target.unwrap_or(current) == next =>
        {
            Ok(())
        }
        (Some(_), SourceMotion::Jump { current: next, .. })
            if kind(root) == Some(MotionKind::KINEMATIC) && current == next && target.is_none() =>
        {
            Ok(())
        }
        _ => Err(refuse("source motion disagrees with its rigid root")),
    }
}
