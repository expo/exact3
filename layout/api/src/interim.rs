//! Root-only transport for a solver that publishes an entire tree in one call.
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

impl ConstraintSpace {
    pub fn root(available: [Available; 2], env: EnvRevision) -> Self {
        Self {
            available,
            percent_basis: available.map(|a| match a {
                Available::Definite(v) => Some(v),
                _ => None,
            }),
            env,
            ..Default::default()
        }
    }
}
/// In parent-before-child order, with absolute origins in the publication's root space.
/// The producer supplies the fragment fields and the adapter builds the child lists.
pub struct PublishedBox {
    pub fragment: Fragment,
    pub origin: [LayoutPos; 2],
    pub parent: Option<usize>,
}
pub struct InterimJob<F> {
    arena: FragmentArena,
    base: Option<FragmentId>,
    root: NodeKey,
    space: ConstraintSpace,
    solve: Option<F>,
    accepted: Option<FragmentId>,
}
impl<F> InterimJob<F>
where
    F: FnOnce(&FragmentArena, &ConstraintSpace) -> Vec<PublishedBox>,
{
    pub fn new(
        arena: &FragmentArena,
        base: Option<FragmentId>,
        live_root: NodeKey,
        node: NodeKey,
        space: ConstraintSpace,
        env: EnvRevision,
        solve: F,
    ) -> Result<Self, LayoutRefusal> {
        if node != live_root || space != ConstraintSpace::root(space.available, env) {
            return Err(LayoutRefusal::UnsupportedSpace);
        }
        if let Some(id) = base {
            arena.retain(id)
        }
        Ok(Self {
            arena: arena.clone(),
            base,
            root: node,
            space,
            solve: Some(solve),
            accepted: None,
        })
    }
    pub fn step(&mut self, budget: &mut Budget) -> Poll {
        if self.solve.is_none() || !budget.charge(1) {
            return Poll::Yielded;
        }
        let publish = self.solve.take().unwrap();
        let rows = publish(&self.arena, &self.space);
        assert!(rows
            .first()
            .is_some_and(|r| r.parent.is_none() && r.fragment.node == self.root));
        let mut previous = HashMap::new();
        let mut pending: Vec<_> = self.base.into_iter().collect();
        while let Some(id) = pending.pop() {
            let f = self.arena.get(id);
            previous.insert((f.node, f.index), id);
            pending.extend(f.children.iter().map(|c| c.fragment));
        }
        let mut children = vec![Vec::new(); rows.len()];
        let origins: Vec<_> = rows.iter().map(|r| r.origin).collect();
        let mut root = None;
        for (idx, row) in rows.into_iter().enumerate().rev() {
            let mut f = row.fragment;
            let mut placed = core::mem::take(&mut children[idx]);
            placed.reverse();
            f.children = placed.into();
            let root_space = (idx == 0).then(|| {
                let reads = SubtreeDeps {
                    available_block: 1,
                    percentage: [1; 2],
                    ..Default::default()
                };
                self.arena.intern_space(&self.space, &reads)
            });
            if let Some(space) = root_space {
                f.key.0 = space
            }
            let id = match previous.get(&(f.node, f.index)) {
                Some(&id) if f.provisional.is_none() && *self.arena.get(id) == f => {
                    self.arena.retain(id);
                    id
                }
                _ => self.arena.insert(f),
            };
            if let Some(space) = root_space {
                self.arena.release_space(space);
                root = Some(id);
            } else {
                let parent = row.parent.expect("published child requires a parent");
                assert!(parent < idx);
                let delta = |axis: usize| {
                    LayoutSum::from_raw(
                        row.origin[axis]
                            .raw()
                            .saturating_sub(origins[parent][axis].raw()),
                    )
                    .saturate_to_unit()
                };
                children[parent].push(PlacedChild {
                    fragment: id,
                    offset: LayoutPoint {
                        x: delta(0),
                        y: delta(1),
                    },
                });
            }
            // Every edge now owns the reference previously held by the row.
            for child in self.arena.get(id).children.iter() {
                self.arena.release(child.fragment)
            }
        }
        let root = root.unwrap();
        let mut diff = ReceiptDiffJob::new(&self.arena, self.base, root);
        let receipt = loop {
            if let Some(r) = diff.step(&mut Budget::new(256)) {
                break r;
            }
        };
        self.accepted = Some(root);
        Poll::Done(AcceptedLayout { root, receipt })
    }
    pub fn cancel(&mut self) {
        self.solve = None
    }
}
impl<F> Drop for InterimJob<F> {
    fn drop(&mut self) {
        for id in [self.base, self.accepted].into_iter().flatten() {
            self.arena.release(id)
        }
    }
}
/// Recompose parent-relative integer positions for comparison with a root publication.
pub fn absolute_boxes(
    arena: &FragmentArena,
    root: FragmentId,
    origin: [LayoutPos; 2],
) -> HashMap<SceneKey, ([LayoutPos; 2], Geometry)> {
    let mut boxes = HashMap::new();
    let mut stack = vec![(root, origin)];
    while let Some((id, p)) = stack.pop() {
        let f = arena.get(id);
        boxes.insert((f.node, f.index), (p, Geometry::from(f.as_ref())));
        for c in f.children.iter() {
            stack.push((
                c.fragment,
                [
                    LayoutPos::from_raw(p[0].raw().saturating_add(i64::from(c.offset.x.raw()))),
                    LayoutPos::from_raw(p[1].raw().saturating_add(i64::from(c.offset.y.raw()))),
                ],
            ))
        }
    }
    boxes
}
impl<F> Job for InterimJob<F>
where
    F: FnOnce(&FragmentArena, &ConstraintSpace) -> Vec<PublishedBox>,
{
    fn step(&mut self, budget: &mut Budget) -> Poll {
        InterimJob::step(self, budget)
    }
    fn deliver_shaping(
        &mut self,
        _: ShapeTicket,
        _: Result<ShapedRun, ShapeFailure>,
    ) -> Result<(), Stale> {
        Err(Stale)
    }
    fn cancel(mut self) {
        InterimJob::cancel(&mut self)
    }
}
