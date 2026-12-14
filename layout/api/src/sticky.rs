//! Sticky constraints projected from one accepted layout (CSS Position 3 §3.4).
use crate::incremental::finished;
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

type U = LayoutUnit;
const ZERO: U = U::ZERO;

/// Bounds are physical left, top, right, bottom in the scroller's coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StickyConstraint {
    pub root: NodeKey,
    pub epoch: Epoch,
    pub scroller: Option<NodeKey>,
    pub natural: [U; 4],
    pub limits: [U; 4],
    pub port: [U; 4],
    /// Top, right, bottom, left; an automatic side imposes no constraint.
    pub insets: [Option<U>; 4],
    /// The containing block determines which inset yields on each axis.
    pub writing: Writing,
}

impl StickyConstraint {
    pub fn offset(&self, scroll: LayoutPoint) -> LayoutPoint {
        let axis = |i: usize, scroll, start: Option<U>, end: Option<U>, reversed| {
            let [lo, hi] = [self.natural[i], self.natural[i + 2]];
            let room = (self.port[i + 2] - self.port[i]) - (hi - lo);
            let (start, end) = match (start, end) {
                (Some(s), Some(e)) if reversed => (Some(s.min(room - e)), end),
                (Some(s), Some(e)) => (start, Some(e.min(room - s))),
                pair => pair,
            };
            let pull = end.map_or(ZERO, |e| {
                ((self.port[i + 2] + scroll - e) - hi)
                    .max((self.limits[i] - lo).min(ZERO))
                    .min(ZERO)
            });
            let push = start.map_or(ZERO, |s| {
                ((self.port[i] + scroll + s) - lo)
                    .min((self.limits[i + 2] - hi).max(ZERO))
                    .max(ZERO)
            });
            pull + push
        };
        let [top, right, bottom, left] = self.insets;
        let [reverse_x, reverse_y] = self.writing.reversed_physical_axes();
        LayoutPoint {
            x: axis(0, scroll.x, left, right, reverse_x),
            y: axis(1, scroll.y, top, bottom, reverse_y),
        }
    }
}

#[derive(Clone, Copy)]
struct Context {
    writing: Writing,
    scroller: Option<NodeKey>,
    port: [U; 4],
    limits: [U; 4],
    nested_sticky: bool,
    excluded: Option<&'static str>,
}

impl<T: LayoutTree> LayoutJob<T> {
    /// Tests can retain this snapshot of the accepted tree across later writes.
    pub fn sticky_constraints(
        &self,
        viewport: LayoutSize,
        root_origin: LayoutPoint,
    ) -> Result<HashMap<NodeKey, StickyConstraint>, LayoutRefusal> {
        self.project_sticky(viewport, root_origin, |id| self.arena().get(id))
    }

    fn project_sticky(
        &self,
        viewport: LayoutSize,
        root_origin: LayoutPoint,
        mut read: impl FnMut(FragmentId) -> alloc::rc::Rc<Fragment>,
    ) -> Result<HashMap<NodeKey, StickyConstraint>, LayoutRefusal> {
        finished!(self, "sticky_constraints", "batch of writes", "layout");
        let root = self
            .accepted_root()
            .ok_or(LayoutRefusal::UnsupportedSpace)?;
        let tree = self.tree();
        let accepted = read(root);
        if !tree.contains(accepted.node) || accepted.key.1 != tree.epoch(accepted.node) {
            return Err(LayoutRefusal::UnsupportedSpace);
        }
        let viewport = [ZERO, ZERO, viewport.width, viewport.height];
        let initial = Context {
            writing: tree.style(accepted.node).writing,
            scroller: None,
            port: viewport,
            limits: viewport,
            nested_sticky: false,
            excluded: None,
        };
        let mut records = HashMap::new();
        let mut stack = vec![(root, root_origin, initial)];
        while let Some((id, mut origin, mut context)) = stack.pop() {
            let f = read(id);
            let style = tree.style(f.node);
            let natural = [
                origin.x,
                origin.y,
                origin.x + f.size.width,
                origin.y + f.size.height,
            ];
            if matches!(
                style.display,
                Display::Table | Display::TableCell | Display::TableRow
            ) {
                context.excluded = Some("sticky-table");
            }
            if style.position == Position::Sticky {
                if let Some(reason) = context.excluded {
                    return Err(LayoutRefusal::UnlinkedSolver(reason));
                }
                if context.nested_sticky
                    || style.display == Display::Inline
                    || records.contains_key(&f.node)
                {
                    return Err(LayoutRefusal::UnlinkedSolver("sticky-nested-or-inline"));
                }
                let [x, y, right, bottom] = context.port;
                let insets = resolve_lengths(
                    style.inset,
                    [bottom - y, right - x, bottom - y, right - x].map(Some),
                    tree.calc_table(),
                )?;
                let [x, y, right, bottom] = context.limits;
                let basis = self.arena().space(f.key.0).percent_basis[0];
                let [t, r, b, l] = resolve_lengths(style.margin, [basis; 4], tree.calc_table())?
                    .map(Option::unwrap_or_default);
                records.insert(
                    f.node,
                    StickyConstraint {
                        root: accepted.node,
                        epoch: accepted.key.1,
                        scroller: context.scroller,
                        natural,
                        limits: [x + l, y + t, right - r, bottom - b],
                        port: context.port,
                        insets,
                        writing: context.writing,
                    },
                );
                context.nested_sticky = true;
            }
            context.writing = style.writing;
            if style.establishes_columns() {
                context.excluded = Some("sticky-columns");
            }
            let p = f.padding;
            if let Some(scroll) = f.scroll.as_deref() {
                origin = LayoutPoint::default();
                let port = scroll.port;
                context.port = [
                    port.x + p.left,
                    port.y + p.top,
                    port.x + port.width - p.right,
                    port.y + port.height - p.bottom,
                ];
                let area = scroll.overflow;
                context.limits = [
                    port.x + area.x + p.left,
                    port.y + area.y + p.top,
                    port.x + area.x + area.width - p.right,
                    port.y + area.y + area.height - p.bottom,
                ];
                context.scroller = Some(f.node);
                context.nested_sticky = false;
            } else {
                let b = f.border;
                context.limits = [
                    origin.x + b.left + p.left,
                    origin.y + b.top + p.top,
                    natural[2] - b.right - p.right,
                    natural[3] - b.bottom - p.bottom,
                ];
            }
            stack.extend(f.children.iter().map(|child| {
                (
                    self.published_child(child.fragment),
                    LayoutPoint {
                        x: origin.x + child.offset.x,
                        y: origin.y + child.offset.y,
                    },
                    context,
                )
            }));
        }
        Ok(records)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct Children;

    impl SolverFrame for Children {
        fn step(&mut self, ctx: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
            let children = ctx
                .tree
                .children(ctx.node)
                .iter()
                .map(|&node| {
                    let fragment = ctx.arena.insert(Fragment {
                        node,
                        key: (ctx.key.unwrap().0, ctx.tree.epoch(node)),
                        ..Default::default()
                    });
                    PlacedChild {
                        fragment,
                        offset: LayoutPoint::default(),
                    }
                })
                .collect();
            FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(Fragment {
                node: ctx.node,
                key: ctx.key.unwrap(),
                children,
                ..Default::default()
            })))
        }
    }

    pub(crate) fn scene(n: usize, display: Display) -> (LayoutSession, NodeKey) {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                display,
                ..Default::default()
            },
        );
        for _ in 0..n {
            tree.insert(
                Some(root),
                BoxStyle {
                    display: Display::Block,
                    position: Position::Sticky,
                    ..Default::default()
                },
            );
        }
        let mut job = LayoutReleases::default().into_job(
            1,
            1,
            tree,
            SolverRegistry::new(|_, _| Ok(Box::new(Children))),
        );
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        assert!(matches!(job.step(&mut Budget::new(128)), Poll::Done(_)));
        (job, root)
    }

    #[test]
    fn projecting_reads_each_fragment_once_and_scrolling_reads_none() {
        for n in [8, 64] {
            let (job, _) = scene(n, Display::Block);
            for seeded in [false, true] {
                let start = std::time::Instant::now();
                let mut reads = 0;
                let mut read = |id| {
                    reads += 1;
                    job.arena().get(id)
                };
                let records = job
                    .project_sticky(Default::default(), Default::default(), |id| {
                        if seeded {
                            core::hint::black_box(read(id));
                        }
                        read(id)
                    })
                    .unwrap();
                assert_eq!(records.len(), n);
                for value in 0..64 {
                    for record in records.values() {
                        assert_eq!(
                            record.offset(LayoutPoint {
                                x: U::from_raw(value),
                                y: U::from_raw(value)
                            }),
                            LayoutPoint::default()
                        );
                    }
                }
                println!("{n} sticky children, seed {seeded}, {reads} reads including root validation, {:?}", start.elapsed());
                assert_eq!(reads == n + 2, !seeded);
            }
        }
    }

    #[test]
    fn projection_refuses_table_context_and_changed_publication() {
        let (table, _) = scene(1, Display::Table);
        assert_eq!(
            table.sticky_constraints(Default::default(), Default::default()),
            Err(LayoutRefusal::UnlinkedSolver("sticky-table"))
        );
        let (mut job, root) = scene(1, Display::Block);
        let accepted = job.accepted_root();
        let snapshot = job
            .sticky_constraints(Default::default(), Default::default())
            .unwrap();
        let record = snapshot.values().next().unwrap();
        assert_eq!((record.root, record.epoch), (root, job.tree().epoch(root)));
        assert_eq!(
            job.write(move |tree| {
                tree.set_style(
                    root,
                    BoxStyle {
                        position: Position::Relative,
                        ..Default::default()
                    },
                )
            }),
            WriteDisposition::Applied
        );
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        job.cancel();
        assert_eq!(job.accepted_root(), accepted);
        assert_ne!(record.epoch, job.tree().epoch(root));
        assert_eq!(
            job.sticky_constraints(Default::default(), Default::default()),
            Err(LayoutRefusal::UnsupportedSpace)
        );
    }
}
