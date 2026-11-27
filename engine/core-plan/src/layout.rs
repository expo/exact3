use crate::translate::Binding;
use exact_core::{
    layout_seam::MAX_LAYOUT_DEPTH,
    style_ir::{Align, ComputedStyle, Display, FlexDirection, StylePropId as P, StyleValue as V},
};
use exact_plan::Plan;

pub(super) struct BoxStyle {
    width: V,
    height: V,
    display: Display,
    direction: FlexDirection,
    align: Align,
    gap: V,
    inset: bool,
}

impl Default for BoxStyle {
    fn default() -> Self {
        let style = ComputedStyle::default();
        Self {
            width: style.width,
            height: style.height,
            display: style.display,
            direction: style.flex_direction,
            align: style.align,
            gap: style.gap,
            inset: false,
        }
    }
}

impl BoxStyle {
    pub(super) fn apply(&mut self, binding: &Option<Binding>) {
        match *binding {
            Some(Binding::Style(P::WIDTH, v)) => self.width = v,
            Some(Binding::Style(P::HEIGHT, v)) => self.height = v,
            Some(Binding::Style(P::DISPLAY, V::Display(v))) => self.display = v,
            Some(Binding::Style(P::FLEX_DIRECTION, V::FlexDirection(v))) => self.direction = v,
            Some(Binding::Style(P::ALIGN, V::Align(v))) => self.align = v,
            Some(Binding::Style(P::GAP, v)) => self.gap = v,
            Some(Binding::Style(P::PADDING | P::BORDER, v)) => self.inset |= v != V::Length(0),
            _ => {}
        }
    }

    fn main_size(&self, direction: FlexDirection) -> Option<i32> {
        let size = match direction {
            FlexDirection::Row => self.width,
            FlexDirection::Column => self.height,
        };
        match size {
            V::Length(px) if !self.inset => Some(px),
            _ => None,
        }
    }
}

pub(super) fn gaps(p: &Plan, boxes: &[BoxStyle], mut gap: impl FnMut(&str)) {
    #[derive(Default)]
    struct Children {
        visible: i64,
        size: i64,
        unknown: bool,
        first_height: Option<i32>,
        different_heights: bool,
        indefinite_height: bool,
    }

    let mut children: Vec<_> = (0..boxes.len()).map(|_| Children::default()).collect();
    for (node, style) in p.nodes.iter().zip(boxes) {
        if style.display != Display::None {
            if let Some(parent) = node.parent {
                let parent = parent.0 as usize;
                let group = &mut children[parent];
                group.visible += 1;
                match style.main_size(boxes[parent].direction) {
                    Some(size) => group.size += i64::from(size),
                    None => group.unknown = true,
                }
                let height = match style.height {
                    V::Length(px) => Some(px),
                    _ => None,
                };
                if group.visible == 1 {
                    group.first_height = height;
                } else {
                    group.different_heights |= height != group.first_height;
                }
                group.indefinite_height |= height.is_none();
            }
        }
    }

    let mut depths = vec![0; boxes.len()];
    let mut path = Vec::new();
    for (i, (style, kids)) in boxes.iter().zip(children).enumerate() {
        if style.display != Display::None
            && style.inset
            && (style.width != V::Auto || style.height != V::Auto)
        {
            gap("layout.content-box");
        }
        if style.display == Display::Flex && kids.visible > 0 {
            let fits = match (style.main_size(style.direction), style.gap) {
                (Some(main), V::Length(spacing)) if !kids.unknown => {
                    kids.size + (kids.visible - 1) * i64::from(spacing) <= i64::from(main)
                }
                _ => false,
            };
            if !fits {
                gap("layout.flex-shrink");
            }
            // An intrinsic line can offset shorter children or stretch an
            // auto-height child to a taller sibling's height.
            if style.direction == FlexDirection::Row
                && !matches!(style.height, V::Length(_))
                && kids.visible > 1
                && match style.align {
                    Align::Start => false,
                    Align::Center | Align::End => kids.different_heights || kids.indefinite_height,
                    Align::Stretch => kids.indefinite_height,
                }
            {
                gap("layout.flex-line-cross-size");
            }
        }

        // Validation has already established an acyclic parent chain. Cache
        // each depth once, including when parents follow children on the wire.
        let mut at = Some(i);
        while let Some(j) = at.filter(|&j| depths[j] == 0) {
            path.push(j);
            at = p
                .node(exact_plan::NodesId(j as u32))
                .parent
                .map(|parent| parent.0 as usize);
        }
        let mut depth = at.map_or(0, |j| depths[j]);
        while let Some(j) = path.pop() {
            depth += 1;
            depths[j] = depth;
        }
        if depths[i] > MAX_LAYOUT_DEPTH {
            gap("layout.depth");
        }
    }
}
