//! Logical-to-physical coordinate helpers for `layout/block` (`WritingMode::{HorizontalTb, VerticalRl, VerticalLr}`).
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

pub(crate) type U = LayoutUnit;

/// Logical `[inline, block]` pairs `[start, end]` from physical `LayoutSides` (non-RTL-flipped for
/// axis-aligned low/high indexing where inline-start is handled explicitly by `rtl`).
#[inline]
pub(crate) fn physical_axis_sides(writing: Writing, s: LayoutSides) -> [[U; 2]; 2] {
    match writing.mode {
        WritingMode::HorizontalTb => [[s.left, s.right], [s.top, s.bottom]],
        WritingMode::VerticalRl | WritingMode::SidewaysRl => [[s.top, s.bottom], [s.right, s.left]],
        WritingMode::VerticalLr | WritingMode::SidewaysLr => [[s.top, s.bottom], [s.left, s.right]],
    }
}

/// Indices into `[top, right, bottom, left]` for `[inline_low, inline_high]` (unflipped by direction)
/// and `[block_start, block_end]`.
#[inline]
pub(crate) fn axis_side_indices(writing: Writing) -> [[usize; 2]; 2] {
    match writing.mode {
        WritingMode::HorizontalTb => [[3, 1], [0, 2]],
        WritingMode::VerticalRl | WritingMode::SidewaysRl => [[0, 2], [1, 3]],
        WritingMode::VerticalLr | WritingMode::SidewaysLr => [[0, 2], [3, 1]],
    }
}

#[inline]
pub(crate) fn logical_size(writing: Writing, size: LayoutSize) -> [U; 2] {
    if writing.mode.is_vertical() {
        [size.height, size.width]
    } else {
        [size.width, size.height]
    }
}

#[inline]
pub(crate) fn physical_size(writing: Writing, [inline, block]: [U; 2]) -> LayoutSize {
    if writing.mode.is_vertical() {
        LayoutSize {
            width: block,
            height: inline,
        }
    } else {
        LayoutSize {
            width: inline,
            height: block,
        }
    }
}

/// Convert logical `(inline_from_low, block_from_block_start)` of a child box with physical `child_size`
/// inside a parent whose final physical border-box size is `parent_size` into a physical top-left point.
///
/// Notice:
/// - `inline_from_low` is already measured from the physical low edge of the inline axis (left in HTB,
///   top in vertical modes), because `inline_offset` computes RTL from the high edge!
/// - `block_from_start` is measured from the parent's block-start edge (top in HTB, left in VLR, right in VRL).
#[inline]
pub(crate) fn physical_child_origin(
    writing: Writing,
    parent_physical: LayoutSize,
    child_physical: LayoutSize,
    logical_inline_from_low: U,
    logical_block_from_start: U,
) -> LayoutPoint {
    match writing.mode {
        WritingMode::HorizontalTb => LayoutPoint {
            x: logical_inline_from_low,
            y: logical_block_from_start,
        },
        WritingMode::VerticalLr | WritingMode::SidewaysLr => LayoutPoint {
            x: logical_block_from_start,
            y: logical_inline_from_low,
        },
        WritingMode::VerticalRl | WritingMode::SidewaysRl => LayoutPoint {
            x: parent_physical.width - logical_block_from_start - child_physical.width,
            y: logical_inline_from_low,
        },
    }
}

/// Convert a static position `(inline_from_low, block_from_start)` (zero-size point or rectangle of
/// physical `rect_size`) into physical coordinates inside `parent_physical`.
#[inline]
pub(crate) fn physical_static_point(
    writing: Writing,
    parent_physical: LayoutSize,
    rect_size: LayoutSize,
    logical_inline_from_low: U,
    logical_block_from_start: U,
) -> LayoutPoint {
    physical_child_origin(
        writing,
        parent_physical,
        rect_size,
        logical_inline_from_low,
        logical_block_from_start,
    )
}

/// Whether `child` has a perpendicular block axis relative to `parent`.
#[inline]
pub(crate) fn is_orthogonal(parent: Writing, child: Writing) -> bool {
    parent.mode.is_vertical() != child.mode.is_vertical()
}

/// Logical-coordinate representation of an in-flow child's physical `Fragment` size and margins
/// expressed in the parent block container's logical `[inline, block]` coordinate system.
#[derive(Clone, Copy)]
pub(crate) struct LogicalMargins {
    pub inline_low: U,
    pub inline_high: U,
    pub block_start: U,
    pub block_end: U,
}

impl LogicalMargins {
    #[inline]
    pub fn from_physical(writing: Writing, m: LayoutSides) -> Self {
        let [[inline_low, inline_high], [block_start, block_end]] = physical_axis_sides(writing, m);
        Self {
            inline_low,
            inline_high,
            block_start,
            block_end,
        }
    }
}

/// Convert a physical relative-positioning delta `(dx, dy)` into logical `(d_inline_low, d_block_start)`
/// for a parent writing mode so that when `remap_vertical_placements` maps logical coordinates back
/// to physical coordinates, the exact physical shift `(dx, dy)` is applied!
#[inline]
pub(crate) fn physical_shift_to_logical(writing: Writing, delta: LayoutPoint) -> LayoutPoint {
    match writing.mode {
        WritingMode::HorizontalTb => delta,
        WritingMode::VerticalLr | WritingMode::SidewaysLr => LayoutPoint {
            x: delta.y,
            y: delta.x,
        },
        WritingMode::VerticalRl | WritingMode::SidewaysRl => LayoutPoint {
            x: delta.y,
            y: U::ZERO - delta.x,
        },
    }
}

/// Physical border-box size of a vertical block container once inline (`self.metrics.used(0, self.width)`)
/// and block (`self.height`) are known.
#[inline]
pub(crate) fn final_physical_size(
    writing: Writing,
    logical_inline: U,
    logical_block: U,
) -> LayoutSize {
    physical_size(writing, [logical_inline, logical_block])
}

/// Convert a vertical block's `Bubble` list and placed children/pending OOFs to physical coordinates
/// after flow and content-alignment complete, BEFORE `Phase::Position` resolves positioned boxes.
pub(crate) fn finalize_vertical_flow(
    writing: Writing,
    parent_physical: LayoutSize,
    children: &mut ChildList,
    pending_oof: &mut alloc::collections::VecDeque<OutOfFlow>,
    arena: &FragmentArena,
    tree: &dyn LayoutTree,
) {
    if !writing.mode.is_vertical() {
        return;
    }
    // Remap direct static positions recorded in logical coords first.
    for entry in pending_oof.iter_mut() {
        let rect_size = entry.static_rect.map_or(LayoutSize::default(), |r| r.size);
        entry.static_position = physical_static_point(
            writing,
            parent_physical,
            rect_size,
            entry.static_position.x,
            entry.static_position.y,
        );
    }
    // Remap placed in-flow children from logical to physical coordinates, and forward their
    // out-of-flow descendants using the TRUE physical child offsets!
    for i in 0..children.len() {
        let placed = *children.get(i).unwrap();
        let child_size = arena.with(placed.fragment, |f| f.size);
        let phys = physical_child_origin(
            writing,
            parent_physical,
            child_size,
            placed.offset.x,
            placed.offset.y,
        );
        children[i] = phys;
        let has_oof = arena.with(placed.fragment, |f| !f.out_of_flow.is_empty());
        if has_oof {
            let frag = arena.get(placed.fragment);
            for oof in frag.out_of_flow.iter() {
                pending_oof.push_back(oof.forwarded(phys, &frag, tree));
            }
        }
    }
}

/// Recompute physical `overflow` and `scroll_content` for a vertical block container after all
/// children (in-flow + positioned) have been placed in physical coordinates.
pub(crate) fn rebuild_vertical_overflow_and_scroll(
    writing: Writing,
    style: &BoxStyle,
    parent_physical: LayoutSize,
    children: &ChildList,
    arena: &FragmentArena,
    tree: &dyn LayoutTree,
) -> (LayoutRect, Option<alloc::boxed::Box<ScrollGeometry>>) {
    let mut overflow = LayoutRect {
        width: parent_physical.width,
        height: parent_physical.height,
        ..Default::default()
    };
    let mut scroll = style.is_scroll_container().then(ScrollContent::default);
    let port = style.scrollport(parent_physical);
    let reverse = writing.reversed_physical_axes();
    for child in children.iter() {
        let (node, f_size, r) = arena.with(child.fragment, |f| {
            let cs = tree.style(f.node);
            (f.node, f.size, f.overflow_for_parent(cs))
        });
        let cs = tree.style(node);
        if let Some(sc) = &mut scroll {
            if matches!(cs.position, Position::Absolute | Position::Fixed) {
                sc.include_positioned(r, child.offset, f_size, port, reverse);
            } else {
                sc.include_in_flow(r, child.offset, port, reverse);
                sc.include_flow(
                    child.offset,
                    f_size,
                    LayoutSides::default(),
                    style.border,
                    reverse,
                );
            }
        } else if has_scrollable_area(r) {
            let left = child.offset.x + r.x;
            let top = child.offset.y + r.y;
            let x = overflow.x.min(left);
            let y = overflow.y.min(top);
            overflow = LayoutRect {
                x,
                y,
                width: (overflow.x + overflow.width).max(left + r.width) - x,
                height: (overflow.y + overflow.height).max(top + r.height) - y,
            };
        }
    }
    let finished_scroll = scroll.and_then(|sc| sc.finish(style, parent_physical, reverse));
    if let Some(sc) = finished_scroll.as_deref() {
        overflow = sc.border_overflow(parent_physical);
    }
    (overflow, finished_scroll)
}

/// Build a child's `ConstraintSpace` from a parent block frame's logical percent basis & available space,
/// properly swapping axes when `child` is orthogonal to `parent` (CSS Writing Modes 3 §7.3.1).
pub(crate) fn orthogonal_child_space(
    parent_writing: Writing,
    parent_basis: [Option<U>; 2],
    parent_available: [Available; 2],
    child_writing: Writing,
    env: EnvRevision,
) -> ConstraintSpace {
    if !is_orthogonal(parent_writing, child_writing) {
        return ConstraintSpace {
            available: [
                parent_basis[0].map_or(parent_available[0], Available::Definite),
                parent_basis[1].map_or(Available::MaxContent, Available::Definite),
            ],
            percent_basis: parent_basis,
            writing: child_writing,
            env,
            ..Default::default()
        };
    }
    // CSS Writing Modes 3 §7.3.1:
    // Child's inline axis is parent's block axis; child's block axis is parent's inline axis.
    let child_inline_avail = match parent_basis[1] {
        Some(b) => Available::Definite(b),
        None => match parent_available[1] {
            Available::Definite(b) => Available::Definite(b),
            other => other,
        },
    };
    let child_block_avail = match parent_basis[0] {
        Some(i) => Available::Definite(i),
        None => parent_available[0],
    };
    ConstraintSpace {
        available: [child_inline_avail, child_block_avail],
        percent_basis: [parent_basis[1], parent_basis[0]],
        new_formatting_context: true,
        writing: child_writing,
        env,
        ..Default::default()
    }
}
