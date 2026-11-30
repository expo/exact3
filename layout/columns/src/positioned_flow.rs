//! A positioned descendant of an in-flow containing block follows the
//! column containing its own aligned block offset, including overflow columns.
use super::*;

pub(super) fn can_place(style: &BoxStyle, outer: &BoxStyle) -> bool {
    style.position == Position::Relative
        && (style.display == Display::Block
            || matches!(style.display, Display::Flex | Display::Grid)
                && !outer.is_scroll_container()
                && outer.column_style().fill == ColumnFill::Auto
                && matches!(outer.size[1], LengthValue::Px(_)))
        && !style.is_scroll_container()
        && !style.establishes_columns()
        && style.float == FloatSide::None
}

/// A direct block at the same block-start as its positioned parent has
/// the parent's cut ordinals until its own border box ends.
pub(super) fn aligned_leaf(ctx: &StepContext<'_>, parent: &Fragment) -> Option<PlacedChild> {
    let child = *parent.children.get(0)?;
    let f = ctx.arena.get(child.fragment);
    let plain = |f: &Fragment| {
        let s = ctx.tree.style(f.node);
        s.display == Display::Block
            && !s.establishes_columns()
            && !s.is_scroll_container()
            && !s.column_style().avoid_inside
            && !s.column_style().clone_decorations
            && s.column_style().breaks == [ColumnBreak::Auto; 2]
            && f.lines.is_none()
            && f.padding == LayoutSides::default()
            && f.border == LayoutSides::default()
    };
    (parent.children.len() == 1
        && child.offset.y == ZERO
        && f.size.height <= parent.size.height
        && plain(parent)
        && plain(&f)
        && f.children.is_empty()
        && !cut::monolithic(ctx.tree, f.node)
        && ctx.tree.style(f.node).position == Position::Static
        && ctx.tree.style(f.node).float == FloatSide::None)
        .then_some(child)
}

impl Columns {
    fn track_x(&self, column: u32, direction: Direction) -> U {
        let tracks = self.tracks.as_ref().unwrap();
        let advance = tracks.offset(column);
        self.metrics.start.x
            + match direction {
                Direction::Ltr => advance,
                Direction::Rtl => self.metrics.inner(0).unwrap() - tracks.width - advance,
            }
    }

    fn flow_band(&self, top: U, _budget: &mut Budget) -> (u32, U, U) {
        let i = self
            .record
            .partition_point(|c| {
                #[cfg(debug_assertions)]
                {
                    _budget.layout_work.column_position_probes += 1;
                }
                c.start <= top
            })
            .saturating_sub(1);
        let start = self.record[i].start;
        if let Some(next) = self.record.get(i + 1) {
            return (i as u32, start, next.start);
        }
        let pitch = self.available_block;
        let extra = (top - start).max(ZERO).raw() / pitch.raw();
        let start = start + unit(i64::from(extra) * i64::from(pitch.raw()));
        (
            (i as u32).saturating_add(extra as u32),
            start,
            start + pitch,
        )
    }

    pub(super) fn positioned_in_flow(
        &mut self,
        ctx: &StepContext<'_>,
        shift: U,
        used: U,
        _budget: &mut Budget,
    ) -> Result<(), LayoutRefusal> {
        let style = ctx.tree.style(ctx.node);
        let direction = style.writing.direction;
        let track_width = self.tracks.as_ref().unwrap().width;
        let inner_shift = if self.available_block > used {
            ZERO
        } else {
            shift
        };
        for (at, original) in std::mem::take(&mut self.placed_containers) {
            let parent = self.children[at];
            let frag = ctx.arena.get(parent.fragment);
            let py = parent.offset.y - self.metrics.start.y - self.row;
            let original_parent = self.flow_containers[&frag.node];
            let unbroken = ctx.arena.get(original_parent.fragment);
            let positioned = |p: &PlacedChild| {
                exact_layout_block::positioned(ctx.tree.style(ctx.arena.get(p.fragment).node))
            };
            let mut children: Vec<_> = frag
                .children
                .iter()
                .copied()
                .filter(|p| !positioned(p))
                .collect();
            for &child in unbroken
                .children
                .iter()
                .take(if frag.index == 0 {
                    unbroken.children.len()
                } else {
                    0
                })
                .filter(|p| positioned(p))
            {
                let f = ctx.arena.get(child.fragment);
                if self.available_block == ZERO {
                    children.push(child);
                    continue;
                }
                let top = original_parent.offset.y + child.offset.y + shift;
                let mut start = top;
                let bottom = top + f.size.height;
                let mut ordinal = 0;
                loop {
                    let (k, band, end) = self.flow_band(start, _budget);
                    #[cfg(debug_assertions)]
                    {
                        _budget.layout_work.column_position_pieces += 1;
                    }
                    let offset = LayoutPoint {
                        x: child.offset.x
                            + (self.track_x(k, direction) - self.track_x(original, direction)),
                        y: start - band - py + inner_shift - shift,
                    };
                    let height = (bottom.min(end) - start).max(ZERO);
                    let fragment = if height == f.size.height {
                        child.fragment
                    } else {
                        // Decorations and independent inner breaks need a separate continuation.
                        if (!f.children.is_empty() && aligned_leaf(ctx, &f).is_none())
                            || f.lines.is_some()
                            || f.padding != LayoutSides::default()
                            || f.border != LayoutSides::default()
                            || f.scroll.is_some()
                            || (ordinal > self.column && end < bottom)
                        {
                            return Err(LayoutRefusal::UnsupportedFragmentation(
                                "positioned contents across a column boundary",
                            ));
                        }
                        let mut contents = Vec::new();
                        if let Some(p) = aligned_leaf(ctx, &f) {
                            let leaf = ctx.arena.get(p.fragment);
                            let consumed = start - top;
                            if ordinal == 0 || consumed < leaf.size.height {
                                let kept = height.min(leaf.size.height - consumed);
                                let mut p = p;
                                if kept != leaf.size.height {
                                    p.fragment = ctx.arena.insert(Fragment {
                                        index: leaf.index + ordinal,
                                        size: LayoutSize {
                                            height: kept,
                                            ..leaf.size
                                        },
                                        overflow: LayoutRect {
                                            height: kept,
                                            ..leaf.overflow
                                        },
                                        ..(*leaf).clone()
                                    });
                                    self.refs.push(p.fragment);
                                }
                                contents.push(p);
                            }
                        }
                        let id = ctx.arena.insert(Fragment {
                            children: contents.into(),
                            index: f.index + ordinal,
                            size: LayoutSize { height, ..f.size },
                            overflow: LayoutRect {
                                height,
                                ..f.overflow
                            },
                            ..(*f).clone()
                        });
                        self.refs.push(id);
                        id
                    };
                    children.push(PlacedChild { fragment, offset });
                    if k > self.column {
                        let place = LayoutPoint {
                            x: self.track_x(k, direction),
                            y: self.metrics.start.y + self.row + inner_shift - shift,
                        };
                        self.scroll.include(
                            LayoutRect {
                                width: track_width,
                                height: self.available_block,
                                ..Default::default()
                            },
                            place,
                        );
                    }
                    if end >= bottom {
                        break;
                    }
                    if end <= start {
                        return Err(LayoutRefusal::UnsupportedFragmentation(
                            "a positioned box beyond the representable column extent",
                        ));
                    }
                    ordinal += 1;
                    start = end;
                }
            }
            let mut bounds = LayoutRect {
                width: frag.size.width,
                height: frag.size.height,
                ..Default::default()
            };
            if let Some(id) = frag.lines {
                for line in ctx.arena.lines(id).iter() {
                    bounds = cut::union(bounds, line.bounds());
                }
            }
            for p in &children {
                let f = ctx.arena.get(p.fragment);
                let child_style = ctx.tree.style(f.node);
                let rect = f.overflow_for_parent(child_style);
                if exact_layout_block::positioned(child_style) {
                    // Positioned overflow belongs to the row, even where
                    // the piece lies beyond its in-flow containing block.
                    let at = LayoutPoint {
                        x: parent.offset.x + p.offset.x,
                        y: parent.offset.y + p.offset.y,
                    };
                    if style.is_scroll_container() {
                        self.scrolled.push((rect, at));
                    } else {
                        self.scroll.include(rect, at);
                    }
                } else {
                    bounds = cut::union(
                        bounds,
                        LayoutRect {
                            x: rect.x + p.offset.x,
                            y: rect.y + p.offset.y,
                            ..rect
                        },
                    );
                }
            }
            if children.iter().ne(frag.children.iter()) || bounds != frag.overflow {
                let id = ctx.arena.insert(Fragment {
                    children: children.into(),
                    overflow: bounds,
                    ..(*frag).clone()
                });
                self.refs.push(id);
                self.children[at].fragment = id;
            }
            let rect = bounds;
            if style.is_scroll_container() {
                self.scrolled.push((rect, parent.offset));
            } else {
                self.scroll.include(rect, parent.offset);
            }
        }
        Ok(())
    }
}
