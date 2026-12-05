//! On-demand painting order of accepted block, flex and grid fragments.
use crate::incremental::finished;
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

/// Paint-only computed values. An effect includes isolation, non-unit
/// opacity or a transform that establishes a stacking context.
#[derive(Clone, Copy, Default)]
pub struct PaintStyle {
    pub z_index: Option<i32>,
    pub isolates: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintFragment {
    pub node: NodeKey,
    pub index: u32,
    pub bounds: LayoutRect,
    /// The part of the border box inside all rectangular overflow clips, at rest.
    pub visible_bounds: LayoutRect,
}

enum Entry {
    Box(PaintFragment),
    Group(usize),
}

impl<T: LayoutTree> LayoutJob<T> {
    /// Paint in returned order. Coordinates are relative to the accepted root.
    /// Mark a document element as isolated. A subtree root can itself
    /// participate in its enclosing stacking context. Public for tests.
    pub fn paint_order(
        &self,
        paint: impl FnMut(NodeKey) -> PaintStyle,
    ) -> Result<Vec<PaintFragment>, LayoutRefusal> {
        self.project_paint(|id| self.arena().get(id), paint)
    }

    fn project_paint(
        &self,
        mut read: impl FnMut(FragmentId) -> alloc::rc::Rc<Fragment>,
        mut paint: impl FnMut(NodeKey) -> PaintStyle,
    ) -> Result<Vec<PaintFragment>, LayoutRefusal> {
        finished!(self, "paint_order", "batch of writes", "layout");
        let root = self
            .accepted_root()
            .ok_or(LayoutRefusal::UnsupportedSpace)?;
        let tree = self.tree();
        let mut boxes = HashMap::<NodeKey, Vec<PaintFragment>>::new();
        let mut fragments = vec![(root, LayoutPoint::default(), [None; 2])];
        while let Some((id, origin, mut clip)) = fragments.pop() {
            let f = read(id);
            if !tree.contains(f.node) || f.key.1 != tree.epoch(f.node) {
                return Err(LayoutRefusal::UnsupportedSpace);
            }
            let bounds = LayoutRect {
                x: origin.x,
                y: origin.y,
                width: f.size.width,
                height: f.size.height,
            };
            let intersect =
                |a: LayoutUnit, b: LayoutUnit, limit: Option<(LayoutUnit, LayoutUnit)>| {
                    limit.map_or((a, b), |(lo, hi)| (a.max(lo), b.min(hi)))
                };
            let (x, right) = intersect(bounds.x, bounds.x + bounds.width, clip[0]);
            let (y, bottom) = intersect(bounds.y, bounds.y + bounds.height, clip[1]);
            boxes.entry(f.node).or_default().push(PaintFragment {
                node: f.node,
                index: f.index,
                bounds,
                visible_bounds: LayoutRect {
                    x,
                    y,
                    width: (right - x).max(LayoutUnit::ZERO),
                    height: (bottom - y).max(LayoutUnit::ZERO),
                },
            });
            let style = tree.style(f.node);
            let port = style.scrollport(f.size);
            for (axis, (start, length)) in [
                (origin.x + port.x, port.width),
                (origin.y + port.y, port.height),
            ]
            .into_iter()
            .enumerate()
            {
                let logical = axis ^ usize::from(style.writing.mode != WritingMode::HorizontalTb);
                if style.overflow[logical] != Overflow::Visible {
                    clip[axis] = Some(intersect(start, start + length, clip[axis]));
                }
            }
            for c in f.children.iter() {
                fragments.push((
                    c.fragment,
                    LayoutPoint {
                        x: origin.x + c.offset.x,
                        y: origin.y + c.offset.y,
                    },
                    clip,
                ));
            }
        }

        // Each group starts with its owner's background. The stable ordering
        // within each phase follows order-modified document order, including
        // a positioned descendant placed elsewhere in the fragment tree.
        let root = read(root).node;
        let mut groups: Vec<Vec<((i8, i32), Entry)>> = vec![Vec::new()];
        let mut nodes = vec![(root, 0, 0, false)];
        while let Some((node, context, flow, item)) = nodes.pop() {
            let s = tree.style(node);
            if s.display == Display::None {
                continue;
            }
            if s.float != FloatSide::None
                || !matches!(s.display, Display::Block | Display::Flex | Display::Grid)
                || !tree.text(node).is_empty()
            {
                return Err(LayoutRefusal::UnlinkedSolver("paint-inline-or-float"));
            }
            let p = paint(node);
            let positioned = s.position != Position::Static;
            let level = p.z_index.filter(|_| positioned || item);
            let isolates = level.is_some()
                || p.isolates
                || matches!(s.position, Position::Fixed | Position::Sticky);
            let (context, flow, phase) = if positioned || isolates {
                let id = groups.len();
                let z = level.unwrap_or(0);
                let phase = if z < 0 {
                    -1
                } else if z == 0 {
                    2
                } else {
                    3
                };
                groups[context].push(((phase, z), Entry::Group(id)));
                groups.push(Vec::new());
                (if isolates { id } else { context }, id, (-2, 0))
            } else if item {
                let id = groups.len();
                groups[flow].push(((1, 0), Entry::Group(id)));
                groups.push(Vec::new());
                (context, id, (-2, 0))
            } else {
                (context, flow, (0, 0))
            };
            if let Some(mut pieces) = boxes.remove(&node) {
                pieces.sort_by_key(|f| f.index);
                groups[flow].extend(pieces.into_iter().map(|f| (phase, Entry::Box(f))));
            }
            let items = matches!(s.display, Display::Flex | Display::Grid);
            let mut children = tree.children(node).to_vec();
            if items {
                children.sort_by_key(|&child| {
                    let style = tree.style(child);
                    if matches!(style.position, Position::Absolute | Position::Fixed) {
                        0
                    } else {
                        style.order
                    }
                });
            }
            nodes.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|child| (child, context, flow, items)),
            );
        }
        if !boxes.is_empty() {
            return Err(LayoutRefusal::UnlinkedSolver("paint-anonymous-fragment"));
        }
        let mut output = Vec::new();
        let mut stack = vec![Entry::Group(0)];
        while let Some(entry) = stack.pop() {
            match entry {
                Entry::Box(f) => output.push(f),
                Entry::Group(id) => {
                    let entries = &mut groups[id];
                    entries.sort_by_key(|(key, _)| *key);
                    stack.extend(entries.drain(..).rev().map(|(_, e)| e));
                }
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sticky::tests::scene;

    #[test]
    fn paint_snapshots_read_each_box_once() {
        for n in [16, 128] {
            for display in [Display::Block, Display::Flex, Display::Grid] {
                let (job, _) = scene(n, display);
                for seed in [false, true] {
                    let mut reads = 0;
                    let mut styles = 0;
                    let mut read = |id| {
                        reads += 1;
                        job.arena().get(id)
                    };
                    let start = std::time::Instant::now();
                    let order = job
                        .project_paint(
                            |id| {
                                if seed {
                                    core::hint::black_box(read(id));
                                }
                                read(id)
                            },
                            |_| {
                                styles += 1;
                                PaintStyle::default()
                            },
                        )
                        .unwrap();
                    assert_eq!(order.len(), n + 1);
                    assert_eq!(styles, n + 1);
                    assert_eq!(reads == n + 2, !seed);
                    println!("{display:?} {n} children, seed {seed}, {reads} fragment reads, {styles} style reads, {:?}",start.elapsed());
                }
            }
        }
    }

    #[test]
    fn a_cancelled_or_refused_layout_preserves_the_paint_snapshot() {
        let (mut job, root) = scene(1, Display::Block);
        let before = job.paint_order(|_| Default::default()).unwrap();
        let accepted = job.accepted_root();
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        job.cancel();
        assert_eq!(job.accepted_root(), accepted);
        assert_eq!(job.paint_order(|_| Default::default()).unwrap(), before);
        assert_eq!(
            job.write(move |tree| {
                tree.set_style(
                    root,
                    BoxStyle {
                        display: Display::Table,
                        ..Default::default()
                    },
                );
            }),
            WriteDisposition::Applied
        );
        assert_eq!(
            job.paint_order(|_| Default::default()),
            Err(LayoutRefusal::UnsupportedSpace)
        );
        let (unpainted, _) = scene(2, Display::Inline);
        assert_eq!(
            unpainted.paint_order(|_| Default::default()),
            Err(LayoutRefusal::UnlinkedSolver("paint-inline-or-float"))
        );
        assert_eq!(before.len(), 2);
    }
}
