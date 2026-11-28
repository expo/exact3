//! The generated container link runs one independent block or flex formatting context.
use exact_core::{
    layout_seam::{
        Container, ContainerContext, ContainerItem, ContainerReceipt, ContainerResult, LeafSource,
        PlacedItem, Rect,
    },
    style_ir::{Align, StyleValue},
    CoreFault,
};
use exact_layout::*;

fn px(units: i32) -> LengthValue {
    LengthValue::Px(units as f32 / 64.)
}

/// Retain the decimal percentage until the job supplies its typed basis.
fn length(v: StyleValue, basis: i32) -> Result<LengthValue, CoreFault> {
    Ok(match v {
        StyleValue::Percent(p) => LengthValue::AuthoredPercent(
            format!("{p}e-2")
                .parse()
                .map_err(|_| CoreFault::MalformedStyle)?,
        ),
        _ => v.length(basis)?.map_or(LengthValue::Auto, px),
    })
}

struct Measured(std::rc::Rc<LeafSource>);
impl MeasureLeaf for Measured {
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let m = match known[0] {
            Some(w) => (self.0.at_width)(w.raw()).map_err(|_| LeafFailure::InvalidReply)?,
            None => self.0.natural,
        };
        let unit = LayoutUnit::from_raw;
        let mut result = LeafMetrics::fixed([
            known[0].unwrap_or(unit(m.width)),
            known[1].unwrap_or(unit(m.height)),
        ]);
        result.baseline = Some(unit(m.baseline).min(result.size[1]));
        result.contributions[0] = MinMaxSizes {
            min_content: unit(self.0.minimum.width),
            max_content: unit(self.0.natural.width),
        };
        Ok(result)
    }
}

pub fn solve(candidate: ContainerContext<'_>) -> ContainerResult {
    candidate.run(job)
}

/// The block or flex job on typed items, as `solve` runs it.
pub fn job(container: &Container, items: &[ContainerItem]) -> Result<ContainerReceipt, CoreFault> {
    let mut registry = block_registry();
    exact_layout_flex::register_flex(&mut registry);
    solve_job(container, items, registry)
}

pub fn solve_block(candidate: ContainerContext<'_>) -> ContainerResult {
    candidate.run(|container, items| solve_job(container, items, block_registry()))
}

/// `solve` for a plan with no text: block flow without its inline phase, so the product
/// links none of the text crates.
pub fn solve_without_inline(candidate: ContainerContext<'_>) -> ContainerResult {
    candidate.run(|container, items| {
        let mut registry = registry(exact_layout_block::block_factory_without_inline);
        exact_layout_flex::register_flex(&mut registry);
        solve_job(container, items, registry)
    })
}

/// `solve_block` for a plan with no text.
pub fn solve_block_without_inline(candidate: ContainerContext<'_>) -> ContainerResult {
    candidate.run(|container, items| {
        let registry = registry(exact_layout_block::block_factory_without_inline);
        solve_job(container, items, registry)
    })
}

fn block_registry() -> SolverRegistry {
    registry(exact_layout_block::block_factory)
}

fn registry(block: exact_layout::SolverFactory) -> SolverRegistry {
    let mut registry = SolverRegistry::new(block);
    registry.register_measured_leaves();
    registry
}

/// The keyword a style index names in `table`.
fn pick<T: Copy>(table: &[T], index: u16) -> Result<T, CoreFault> {
    table
        .get(usize::from(index))
        .copied()
        .ok_or(CoreFault::MalformedStyle)
}

fn overflow([x, y]: [u16; 2]) -> Result<[Overflow; 2], CoreFault> {
    use Overflow::*;
    let keyword = |axis| pick(&[Visible, Hidden, Scroll, Auto, Clip], axis);
    Ok([keyword(x)?, keyword(y)?])
}

/// A pair of authored sizes, each against its own axis of the container.
fn axes(v: [StyleValue; 2], c: &Container) -> Result<[LengthValue; 2], CoreFault> {
    Ok([length(v[0], c.space.width)?, length(v[1], c.space.height)?])
}

/// Content distribution, by the index both properties share.
const CONTENT: [(JustifyContent, AlignContent); 10] = {
    use AlignContent as A;
    use JustifyContent as J;
    [
        (J::Normal, A::Normal),
        (J::Start, A::Start),
        (J::End, A::End),
        (J::Center, A::Center),
        (J::FlexStart, A::FlexStart),
        (J::FlexEnd, A::FlexEnd),
        (J::SpaceBetween, A::SpaceBetween),
        (J::SpaceAround, A::SpaceAround),
        (J::SpaceEvenly, A::SpaceEvenly),
        (J::Stretch, A::Stretch),
    ]
};

fn insert_item(
    tree: &mut SimpleTree,
    parent: NodeKey,
    item: &ContainerItem,
    container: &Container,
    writing: Writing,
    fill_block: bool,
) -> Result<NodeKey, CoreFault> {
    let [top, right, bottom, left] = item.border.map(LayoutUnit::from_raw);
    let [pt, pr, pb, pl] = item.padding.map(|p| length(p, container.space.width));
    let node = tree.insert(
        Some(parent),
        BoxStyle {
            display: Display::Block,
            min_size: axes(item.limits[0], container)?,
            max_size: axes(item.limits[1], container)?,
            size: match axes(item.size, container)? {
                [_, height] if fill_block => [LengthValue::Percent(1.), height],
                size => size,
            },
            box_sizing: if item.border_box {
                BoxSizing::BorderBox
            } else {
                BoxSizing::ContentBox
            },
            padding: [pt?, pr?, pb?, pl?],
            border: LayoutSides {
                top,
                right,
                bottom,
                left,
            },
            overflow: overflow(item.overflow)?,
            flex_shrink: item.shrink,
            align_self: pick(
                &[
                    AlignSelf::Auto,
                    AlignSelf::Normal,
                    AlignSelf::Start,
                    AlignSelf::End,
                    AlignSelf::Center,
                    AlignSelf::FlexStart,
                    AlignSelf::FlexEnd,
                    AlignSelf::Stretch,
                    AlignSelf::Baseline,
                ],
                item.align_self,
            )?,
            writing,
            ..Default::default()
        },
    );
    if let Some(leaf) = &item.leaf {
        tree.set_measured_leaf(
            node,
            tree.epoch(node),
            Some(std::rc::Rc::new(Measured(leaf.clone()))),
        )
        .map_err(|_| CoreFault::StaleSlot)?;
    }
    Ok(node)
}

fn solve_job(
    container: &Container,
    items: &[ContainerItem],
    registry: SolverRegistry,
) -> Result<ContainerReceipt, CoreFault> {
    let mut tree = SimpleTree::default();
    // A width the surrounding layout does not give is the root's fit-content width,
    // which the block solver gives a float of the available width.
    let wrapper = (!container.width_is_definite).then(|| {
        tree.insert(
            None,
            BoxStyle {
                display: Display::Block,
                size: [px(container.space.width), LengthValue::Auto],
                ..Default::default()
            },
        )
    });
    let writing = Writing {
        direction: [Direction::Ltr, Direction::Rtl][usize::from(container.rtl)],
        ..Default::default()
    };
    let w = LayoutUnit::from_raw(container.space.width);
    let h = container
        .height_is_definite
        .then(|| LayoutUnit::from_raw(container.space.height));
    let root = tree.insert(
        wrapper,
        BoxStyle {
            float: wrapper.map_or(FloatSide::None, |_| FloatSide::Left),
            display: if container.flex {
                Display::Flex
            } else {
                Display::Block
            },
            overflow: overflow(container.overflow)?,
            flex_direction: if container.row {
                FlexDirection::Row
            } else {
                FlexDirection::Column
            },
            flex_wrap: match container.wrap {
                0 => FlexWrap::Nowrap,
                1 => FlexWrap::Wrap,
                2 => FlexWrap::WrapReverse,
                _ => return Err(CoreFault::MalformedStyle),
            },
            align_items: match container.align {
                Align::Center => AlignItems::Center,
                Align::End => AlignItems::End,
                Align::Start => AlignItems::Start,
                Align::Stretch => AlignItems::Stretch,
                Align::FlexStart => AlignItems::FlexStart,
                Align::FlexEnd => AlignItems::FlexEnd,
                Align::Baseline => AlignItems::Baseline,
            },
            size: [
                wrapper.map_or(px(container.space.width), |_| LengthValue::Auto),
                h.map_or(LengthValue::Auto, |_| px(container.space.height)),
            ],
            writing,
            gap: [px(container.gap[1]), px(container.gap[0])],
            justify_content: pick(&CONTENT, container.justify)?.0,
            align_content: pick(&CONTENT, container.align_content)?.1,
            ..Default::default()
        },
    );
    let mut nodes = Vec::with_capacity(items.len());
    for item in items {
        let fill_block = !container.flex && item.leaf.is_some() && item.size[0] == StyleValue::Auto;
        let node = insert_item(&mut tree, root, item, container, writing, fill_block)?;
        let child = item
            .child
            .as_ref()
            .map(|child| insert_item(&mut tree, node, child, container, writing, true))
            .transpose()?;
        nodes.push((node, child));
    }
    let mut job = LayoutJob::new(1, 1, tree, registry);
    // A fitted root's wrapper is a block.
    let solver = if container.flex && wrapper.is_none() {
        Solver::Flex
    } else {
        Solver::Block
    };
    job.start(
        wrapper.unwrap_or(root),
        ConstraintSpace {
            available: [
                Available::Definite(w),
                h.map_or(Available::MaxContent, Available::Definite),
            ],
            percent_basis: [Some(w), h],
            writing,
            ..Default::default()
        },
        solver,
    )
    .map_err(|_| CoreFault::InvalidPlan)?;
    #[cfg(debug_assertions)]
    let (mut work, mut questions) = (0, 0);
    let accepted = loop {
        let mut budget = Budget::new(1024);
        let result = job.step(&mut budget);
        #[cfg(debug_assertions)]
        {
            work += u64::from(budget.spent);
            questions += u64::from(budget.layout_work.child_questions);
        }
        match result {
            Poll::Done(accepted) => break accepted,
            Poll::Yielded => (),
            Poll::Refused(_) | Poll::NeedsShaping(_) => return Err(CoreFault::InvalidPlan),
        }
    };
    let mut root = job.arena().get(accepted.root);
    if wrapper.is_some() {
        let only = root.children.get(0).filter(|_| root.children.len() == 1);
        root = job
            .arena()
            .get(only.ok_or(CoreFault::MalformedRecord)?.fragment);
    }
    let width = wrapper.map(|_| root.size.width.raw());
    if root.children.len() != items.len() {
        return Err(CoreFault::MalformedRecord);
    }
    let frames = root
        .children
        .iter()
        .zip(items)
        .zip(nodes)
        .map(|((placed, item), (key, inner))| {
            let child = job.arena().get(placed.fragment);
            if child.node != key {
                return Err(CoreFault::StaleSlot);
            }
            let rect = |placed: &PlacedChild, fragment: &Fragment| Rect {
                x: placed.offset.x.raw(),
                y: placed.offset.y.raw(),
                width: fragment.size.width.raw(),
                height: fragment.size.height.raw(),
            };
            let nested = match (inner, item.child.as_deref(), child.children.get(0)) {
                (None, None, None) => None,
                (Some(key), Some(input), Some(placement)) if child.children.len() == 1 => {
                    let fragment = job.arena().get(placement.fragment);
                    if fragment.node != key {
                        return Err(CoreFault::StaleSlot);
                    }
                    Some((input.node, rect(placement, &fragment)))
                }
                _ => return Err(CoreFault::MalformedRecord),
            };
            Ok(PlacedItem {
                node: item.node,
                rect: rect(placed, &child),
                child: nested,
            })
        })
        .collect::<Result<_, _>>()?;
    let scroll = root.scroll.map(|scroll| {
        let r = scroll.overflow;
        Rect {
            x: r.x.raw(),
            y: r.y.raw(),
            width: r.width.raw(),
            height: r.height.raw(),
        }
    });
    Ok(ContainerReceipt {
        scroll,
        width,
        frames,
        #[cfg(debug_assertions)]
        work,
        #[cfg(debug_assertions)]
        questions,
    })
}
