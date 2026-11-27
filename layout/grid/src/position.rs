use super::*;

type U = LayoutUnit;
const ZERO: U = U::ZERO;

#[derive(Clone, Copy)]
struct Axis {
    bounds: U,
    origin: U,
    inset: [Option<U>; 2],
    margin: [Option<U>; 2],
    static_start: U,
    static_size: U,
    align: AlignSelf,
    safe: bool,
}

impl Axis {
    fn room(self) -> U {
        self.bounds
            - self.inset[0].unwrap_or_default()
            - self.inset[1].unwrap_or_default()
            - self.margin[0].unwrap_or_default()
            - self.margin[1].unwrap_or_default()
    }

    fn static_offset(self, extent: U) -> U {
        let start = self.margin[0].unwrap_or_default();
        let free = self.static_size - extent - start - self.margin[1].unwrap_or_default();
        self.static_start
            + start
            + match self.align {
                _ if self.safe && free < ZERO => ZERO,
                AlignSelf::End | AlignSelf::FlexEnd => free,
                AlignSelf::Center => U::from_raw(free.raw().div_euclid(2)),
                _ => ZERO,
            }
    }

    fn offset(self, axis: usize, extent: U) -> U {
        let before = self.margin[0].unwrap_or_default();
        let after = self.margin[1].unwrap_or_default();
        match self.inset {
            [Some(lo), Some(_)] => {
                let free = self.room() - extent;
                let shift = match self.margin {
                    [None, None] if axis == 1 || free >= ZERO => U::from_raw(free.raw() / 2),
                    [None, None] | [Some(_), None] => ZERO,
                    [None, Some(_)] => free,
                    [Some(_), Some(_)] => match self.align {
                        _ if self.safe && free < ZERO => ZERO,
                        AlignSelf::End | AlignSelf::FlexEnd => free,
                        AlignSelf::Center => U::from_raw(free.raw().div_euclid(2)),
                        _ => ZERO,
                    },
                };
                self.origin + lo + before + shift
            }
            [Some(lo), None] => self.origin + lo + before,
            [None, Some(hi)] => self.origin + self.bounds - hi - extent - after,
            [None, None] => self.static_offset(extent),
        }
    }
}

pub(crate) struct Positioned {
    pub node: NodeKey,
    pub space: ConstraintSpace,
    axes: [Axis; 2],
    writing: Writing,
    parent_size: [U; 2],
    parent_offset: LayoutPoint,
    physical_margins: LayoutSides,
    inherited: Option<OutOfFlow>,
    flip: bool,
}

impl Positioned {
    pub fn new(
        ctx: &StepContext<'_>,
        parent: &BoxGeometry,
        size: [U; 2],
        node: NodeKey,
        inherited: Option<OutOfFlow>,
        contains: bool,
        track_edges: [[Option<U>; 2]; 2],
    ) -> Result<Self, UnitDiagnostic> {
        let container = ctx.tree.style(ctx.node);
        let style = ctx.tree.style(node);
        let calc = ctx.tree.calc_table();
        let cb = inherited.and_then(|entry| entry.containing_block);
        let (writing, size, parent_offset, borders) = if let Some(cb) = cb {
            let r = cb.padding_box;
            (
                cb.writing,
                logical_size(
                    cb.writing,
                    LayoutSize {
                        width: r.width,
                        height: r.height,
                    },
                ),
                LayoutPoint { x: r.x, y: r.y },
                [[ZERO; 2]; 2],
            )
        } else {
            (
                parent.writing,
                size,
                LayoutPoint::default(),
                logical_sides(parent.writing, parent.border),
            )
        };
        let origins = [0, 1].map(|a| track_edges[a][0].unwrap_or(borders[a][0]));
        let bounds =
            [0, 1].map(|a| track_edges[a][1].unwrap_or(size[a] - borders[a][1]) - origins[a]);
        let physical = physical_size(writing, bounds);
        let inset = logical_edges(
            writing,
            resolve_lengths(
                style.inset,
                [
                    physical.height,
                    physical.width,
                    physical.height,
                    physical.width,
                ]
                .map(Some),
                calc,
            )?,
        );
        let resolved_margins = resolve_lengths(style.margin, [Some(bounds[0]); 4], calc)?;
        let physical_margins = sides(resolved_margins.map(Option::unwrap_or_default));
        let margin = logical_edges(writing, resolved_margins);
        let axes = std::array::from_fn(|axis| {
            let (align, safe) = if inherited.is_some() {
                (AlignSelf::Normal, false)
            } else {
                item_alignment(container, style, axis)
            };
            let align_in_padding = contains
                && matches!(
                    align,
                    AlignSelf::Center | AlignSelf::End | AlignSelf::FlexEnd
                );
            Axis {
                bounds: bounds[axis],
                origin: origins[axis],
                inset: inset[axis],
                margin: margin[axis],
                static_start: if align_in_padding {
                    origins[axis]
                } else {
                    parent.start[axis]
                },
                static_size: if align_in_padding {
                    bounds[axis]
                } else {
                    size[axis] - parent.edges[axis]
                },
                align,
                safe,
            }
        });
        let flip = (writing.mode == WritingMode::HorizontalTb)
            != (style.writing.mode == WritingMode::HorizontalTb);
        let child_axis = |axis| if flip { 1 - axis } else { axis };
        let mut space = ConstraintSpace {
            writing: style.writing,
            env: parent.env,
            new_formatting_context: true,
            ..Default::default()
        };
        for (axis, a) in axes.iter().copied().enumerate() {
            let i = child_axis(axis);
            space.percent_basis[i] = Some(a.bounds);
            let room = a.room().max(ZERO);
            space.available[i] = Available::Definite(room);
            if style.size[i] == LengthValue::Auto
                && a.inset.iter().all(Option::is_some)
                && matches!(a.align, AlignSelf::Normal | AlignSelf::Stretch)
                && !style.grid_item.replaced
            {
                if i == 0 {
                    if let Some(ratio) = AspectRatio::preferred(style.aspect_ratio)? {
                        if style.size[1] == LengthValue::Auto
                            && axes[1 - axis].inset.contains(&None)
                        {
                            if let Some(max) =
                                resolve_length(style.max_size[1], Some(bounds[1 - axis]), calc)?
                            {
                                space.available[i] = Available::Definite(
                                    ratio
                                        .transfer(
                                            max,
                                            style.writing.mode == WritingMode::HorizontalTb,
                                        )
                                        .min(room),
                                );
                            }
                        }
                    }
                } else {
                    space.fixed[i] = Some((
                        clamp_stretch(
                            style,
                            i,
                            room,
                            Some(a.bounds),
                            Some(bounds[child_axis(0)]),
                            calc,
                        )?,
                        Definite(true),
                    ));
                }
            }
        }
        Ok(Self {
            node,
            space,
            axes,
            writing,
            parent_size: size,
            parent_offset,
            physical_margins,
            inherited,
            flip,
        })
    }

    pub fn needs_intrinsic(&self, style: &BoxStyle) -> bool {
        let inline = self.axes[usize::from(self.flip)];
        style.size[0] == LengthValue::Auto
            && (inline.inset.contains(&None)
                || !matches!(inline.align, AlignSelf::Normal | AlignSelf::Stretch)
                || style.grid_item.replaced)
    }

    pub fn shrink(&mut self, sizes: MinMaxSizes) {
        let Available::Definite(offer) = self.space.available[0] else {
            unreachable!()
        };
        self.space.available[0] =
            Available::Definite(sizes.max_content.min(offer).max(sizes.min_content));
    }

    pub fn needs_static_size(&self, style: &BoxStyle) -> bool {
        let sides = logical_edges(self.writing, style.inset);
        self.axes.iter().enumerate().any(|(axis, a)| {
            sides[axis] == [LengthValue::Auto; 2]
                && match a.align {
                    AlignSelf::Center => true,
                    AlignSelf::End | AlignSelf::FlexEnd => true,
                    _ => false,
                }
        })
    }

    pub fn static_entry(&self, size: LayoutSize) -> OutOfFlow {
        let size = logical_size(self.writing, size);
        let offset = std::array::from_fn(|a| {
            let axis = self.axes[a];
            i64::from((axis.static_offset(size[a]) - axis.margin[0].unwrap_or_default()).raw())
        });
        OutOfFlow {
            node: self.node,
            static_position: physical_offset(self.writing, self.parent_size, [ZERO; 2], offset),
            static_writing: self.writing,
            containing_block: None,
        }
    }

    pub fn offset(&self, physical: LayoutSize) -> LayoutPoint {
        let size = logical_size(self.writing, physical);
        let offset =
            std::array::from_fn(|axis| i64::from(self.axes[axis].offset(axis, size[axis]).raw()));
        let mut p = physical_offset(self.writing, self.parent_size, size, offset);
        p.x = p.x + self.parent_offset.x;
        p.y = p.y + self.parent_offset.y;
        if let Some(inherited) = self.inherited {
            for (axis, a) in self.axes.iter().enumerate() {
                if a.inset == [None; 2] {
                    if (axis == 0) == (self.writing.mode == WritingMode::HorizontalTb) {
                        p.x = inherited.static_offset(0, physical.width, self.physical_margins);
                    } else {
                        p.y = inherited.static_offset(1, physical.height, self.physical_margins);
                    }
                }
            }
        }
        p
    }
}
