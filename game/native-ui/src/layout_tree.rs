//! `exact-layout` style mapping and fragment projection for `ContractSession`.
#![forbid(unsafe_code)]

use crate::eval::{json_number, json_to_string, parse_hex_color, parse_length, parse_px, EvalEnv};
use crate::session::{PaintKind, PaintNode, ViewId};
use contract_syntax::{Attr, Expr};
use exact_layout::{
    AlignContent, AlignItems, AlignSelf, BoxSizing, BoxStyle, Display, FlexDirection, FlexWrap,
    FragmentArena, FragmentId, JustifyContent, LayoutSides, LayoutUnit, LeafSizing, LengthValue,
    NodeKey, Overflow, Position, Rounding,
};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub(crate) struct HandlerBinding {
    pub(crate) action: String,
    pub(crate) args: Vec<serde_json::Value>,
}

#[derive(Clone, Debug)]
pub(crate) struct NodeMeta {
    pub(crate) id: ViewId,
    pub(crate) kind: PaintKind,
    pub(crate) bg: Option<[f32; 4]>,
    pub(crate) border_color: Option<[f32; 4]>,
    pub(crate) border_width: f32,
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) pointer_events_none: bool,
    pub(crate) test_id: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) value: Option<String>,
    pub(crate) placeholder: Option<String>,
    pub(crate) image_source: Option<String>,
    pub(crate) text_color: [f32; 4],
    pub(crate) font_size: f32,
    pub(crate) font_weight: u16,
    pub(crate) tabular_nums: bool,
    pub(crate) press_handler: Option<HandlerBinding>,
    pub(crate) input_handler: Option<HandlerBinding>,
    pub(crate) change_handler: Option<HandlerBinding>,
}

pub(crate) struct ResolvedElement {
    pub(crate) style: BoxStyle,
    pub(crate) meta: NodeMeta,
}

pub(crate) fn eval_handler_attr(env: &EvalEnv<'_>, expr: &Expr) -> Option<HandlerBinding> {
    match expr {
        Expr::Ident(action, _) => Some(HandlerBinding {
            action: action.clone(),
            args: Vec::new(),
        }),
        Expr::Call(action, args, _) => Some(HandlerBinding {
            action: action.clone(),
            args: args.iter().map(|a| env.eval(a)).collect(),
        }),
        _ => None,
    }
}

pub(crate) fn default_box_style(tag: &str) -> BoxStyle {
    let mut style = BoxStyle {
        box_sizing: BoxSizing::BorderBox,
        ..BoxStyle::default()
    };
    match tag {
        "canvas" => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Column;
            style.position = Position::Relative;
            style.size = [LengthValue::Percent(1.0), LengthValue::Percent(1.0)];
        }
        "row" => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Row;
        }
        "column" | "box" => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Column;
        }
        "scroll" => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Column;
            style.overflow = [Overflow::Hidden, Overflow::Scroll];
        }
        "button" => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Row;
            style.align_items = AlignItems::Center;
            style.justify_content = JustifyContent::Center;
        }
        "text" | "input" | "textarea" | "image" => {
            style.display = Display::Block;
            style.leaf_sizing = LeafSizing::Intrinsic;
            style.flex_shrink = 0.0;
        }
        _ => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Column;
        }
    }
    style
}

pub(crate) fn resolve_element(
    id: ViewId,
    tag: &str,
    positional: &[Expr],
    attrs: &[Attr],
    ancestor_pe_none: bool,
    env: &EvalEnv<'_>,
) -> ResolvedElement {
    let mut press_handler = None;
    let mut input_handler = None;
    let mut change_handler = None;
    for a in attrs {
        match a.name.as_str() {
            "press" => press_handler = eval_handler_attr(env, &a.value),
            "input" => input_handler = eval_handler_attr(env, &a.value),
            "change" => change_handler = eval_handler_attr(env, &a.value),
            _ => {}
        }
    }
    let has_press = press_handler.is_some();

    let kind = match tag {
        "canvas" => PaintKind::Canvas,
        "text" => PaintKind::Text,
        "scroll" => PaintKind::ScrollView,
        "input" | "textarea" => PaintKind::TextInput,
        "image" => PaintKind::Image,
        "button" => PaintKind::Button,
        _ if has_press => PaintKind::Button,
        _ => PaintKind::Box,
    };

    let mut style = default_box_style(tag);
    let mut bg = None;
    let mut border_color = None;
    let mut border_width = 0.0_f32;
    let mut radius = 0.0_f32;
    let mut opacity = 1.0_f32;
    let mut explicit_pe = None;
    let mut test_id = None;
    let mut text_color = [1.0_f32, 1.0, 1.0, 1.0];
    let mut font_size = 14.0_f32;
    let mut font_weight = 400_u16;
    let mut tabular_nums = false;
    let mut value_prop = None;
    let mut placeholder_prop = None;
    let mut image_source = (kind == PaintKind::Image)
        .then(|| positional.first().map(|e| json_to_string(&env.eval(e))))
        .flatten();
    let text_content = (kind == PaintKind::Text)
        .then(|| positional.first().map(|e| json_to_string(&env.eval(e))))
        .flatten();

    for a in attrs {
        if matches!(a.name.as_str(), "press" | "input" | "change" | "surface") {
            continue;
        }
        let val = env.eval(&a.value);
        match a.name.as_str() {
            "width" => style.size[0] = parse_length(&val).unwrap_or(style.size[0]),
            "height" => style.size[1] = parse_length(&val).unwrap_or(style.size[1]),
            "min-width" => style.min_size[0] = parse_length(&val).unwrap_or(style.min_size[0]),
            "min-height" => style.min_size[1] = parse_length(&val).unwrap_or(style.min_size[1]),
            "max-width" => style.max_size[0] = parse_length(&val).unwrap_or(style.max_size[0]),
            "max-height" => style.max_size[1] = parse_length(&val).unwrap_or(style.max_size[1]),
            "position" => {
                style.position = match json_to_string(&val).as_str() {
                    "absolute" => Position::Absolute,
                    "relative" => Position::Relative,
                    "fixed" => Position::Fixed,
                    _ => Position::Static,
                }
            }
            "top" => style.inset[0] = parse_length(&val).unwrap_or(style.inset[0]),
            "right" => style.inset[1] = parse_length(&val).unwrap_or(style.inset[1]),
            "bottom" => style.inset[2] = parse_length(&val).unwrap_or(style.inset[2]),
            "left" => style.inset[3] = parse_length(&val).unwrap_or(style.inset[3]),
            "padding" => {
                if let Some(l) = parse_length(&val) {
                    style.padding = [l; 4];
                }
            }
            "padding-top" => style.padding[0] = parse_length(&val).unwrap_or(style.padding[0]),
            "padding-right" => style.padding[1] = parse_length(&val).unwrap_or(style.padding[1]),
            "padding-bottom" => style.padding[2] = parse_length(&val).unwrap_or(style.padding[2]),
            "padding-left" => style.padding[3] = parse_length(&val).unwrap_or(style.padding[3]),
            "margin" => {
                if let Some(l) = parse_length(&val) {
                    style.margin = [l; 4];
                }
            }
            "margin-top" => style.margin[0] = parse_length(&val).unwrap_or(style.margin[0]),
            "margin-right" => style.margin[1] = parse_length(&val).unwrap_or(style.margin[1]),
            "margin-bottom" => style.margin[2] = parse_length(&val).unwrap_or(style.margin[2]),
            "margin-left" => style.margin[3] = parse_length(&val).unwrap_or(style.margin[3]),
            "gap" => {
                if let Some(l) = parse_length(&val) {
                    style.gap = [l, l];
                }
            }
            "row-gap" => style.gap[1] = parse_length(&val).unwrap_or(style.gap[1]),
            "column-gap" => style.gap[0] = parse_length(&val).unwrap_or(style.gap[0]),
            "flex" => {
                style.flex_grow = json_number(&val) as f32;
                style.flex_shrink = 1.0;
                style.flex_basis = LengthValue::Px(0.0);
            }
            "flex-grow" => style.flex_grow = json_number(&val) as f32,
            "flex-shrink" => style.flex_shrink = json_number(&val) as f32,
            "flex-wrap" => {
                style.flex_wrap = match json_to_string(&val).as_str() {
                    "wrap" => FlexWrap::Wrap,
                    "wrap-reverse" => FlexWrap::WrapReverse,
                    _ => FlexWrap::Nowrap,
                }
            }
            "flex-direction" => {
                style.flex_direction = match json_to_string(&val).as_str() {
                    "row" => FlexDirection::Row,
                    "row-reverse" => FlexDirection::RowReverse,
                    "column-reverse" => FlexDirection::ColumnReverse,
                    _ => FlexDirection::Column,
                }
            }
            "justify-content" => {
                style.justify_content = match json_to_string(&val).as_str() {
                    "flex-start" | "start" => JustifyContent::FlexStart,
                    "flex-end" | "end" => JustifyContent::FlexEnd,
                    "center" => JustifyContent::Center,
                    "space-between" => JustifyContent::SpaceBetween,
                    "space-around" => JustifyContent::SpaceAround,
                    "space-evenly" => JustifyContent::SpaceEvenly,
                    _ => style.justify_content,
                }
            }
            "align-items" => {
                style.align_items = match json_to_string(&val).as_str() {
                    "flex-start" | "start" => AlignItems::FlexStart,
                    "flex-end" | "end" => AlignItems::FlexEnd,
                    "center" => AlignItems::Center,
                    "stretch" => AlignItems::Stretch,
                    "baseline" => AlignItems::Baseline,
                    _ => style.align_items,
                }
            }
            "align-self" => {
                style.align_self = match json_to_string(&val).as_str() {
                    "flex-start" | "start" => AlignSelf::FlexStart,
                    "flex-end" | "end" => AlignSelf::FlexEnd,
                    "center" => AlignSelf::Center,
                    "stretch" => AlignSelf::Stretch,
                    _ => style.align_self,
                }
            }
            "align-content" => {
                style.align_content = match json_to_string(&val).as_str() {
                    "flex-start" | "start" => AlignContent::FlexStart,
                    "flex-end" | "end" => AlignContent::FlexEnd,
                    "center" => AlignContent::Center,
                    "space-between" => AlignContent::SpaceBetween,
                    _ => style.align_content,
                }
            }
            "background-color" | "background" => {
                bg = parse_hex_color(&json_to_string(&val)).filter(|c| c[3] > 0.001);
            }
            "color" => {
                if let Some(c) = parse_hex_color(&json_to_string(&val)) {
                    text_color = c;
                }
            }
            "border" => {
                for tok in json_to_string(&val).split_whitespace() {
                    if let Some(px) = tok.strip_suffix("px").and_then(|n| n.parse::<f32>().ok()) {
                        border_width = px;
                    } else if let Some(c) = parse_hex_color(tok) {
                        border_color = Some(c).filter(|c| c[3] > 0.001);
                    }
                }
            }
            "border-width" => border_width = parse_px(&val).unwrap_or(border_width),
            "border-color" => {
                border_color = parse_hex_color(&json_to_string(&val)).filter(|c| c[3] > 0.001);
            }
            "border-radius" => radius = parse_px(&val).unwrap_or(radius),
            "opacity" => {
                let v = json_number(&val) as f32;
                if v.is_finite() {
                    opacity = v.clamp(0.0, 1.0);
                }
            }
            "pointer-events" => match json_to_string(&val).as_str() {
                "none" => explicit_pe = Some("none"),
                "auto" => explicit_pe = Some("auto"),
                _ => {}
            },
            "font-size" => {
                if let Some(px) = parse_px(&val) {
                    font_size = px.max(8.0);
                }
            }
            "font-weight" => {
                let w = json_number(&val) as u16;
                if w > 0 {
                    font_weight = w;
                }
            }
            "font-variant-numeric" => {
                tabular_nums = json_to_string(&val).contains("tabular-nums");
            }
            "testId" => test_id = Some(json_to_string(&val)),
            "value" => value_prop = Some(json_to_string(&val)),
            "placeholder" => placeholder_prop = Some(json_to_string(&val)),
            "src" if kind == PaintKind::Image => image_source = Some(json_to_string(&val)),
            _ => {}
        }
    }

    if border_width > 0.0 {
        let bw = LayoutUnit::saturating_from_f64(f64::from(border_width), Rounding::Trunc)
            .unwrap_or(LayoutUnit::ZERO);
        style.border = LayoutSides {
            top: bw,
            right: bw,
            bottom: bw,
            left: bw,
        };
    }

    let pe_none = match explicit_pe {
        Some("none") => true,
        Some("auto") => false,
        _ => {
            kind == PaintKind::Canvas
                || (ancestor_pe_none
                    && bg.is_none()
                    && !has_press
                    && !matches!(kind, PaintKind::ScrollView | PaintKind::TextInput))
        }
    };

    ResolvedElement {
        style,
        meta: NodeMeta {
            id,
            kind,
            bg,
            border_color,
            border_width,
            radius,
            opacity,
            pointer_events_none: pe_none,
            test_id,
            text: text_content,
            value: (kind == PaintKind::TextInput).then(|| value_prop.unwrap_or_default()),
            placeholder: (kind == PaintKind::TextInput)
                .then_some(placeholder_prop)
                .flatten(),
            image_source,
            text_color,
            font_size,
            font_weight,
            tabular_nums,
            press_handler,
            input_handler,
            change_handler,
        },
    }
}

pub(crate) fn collect_fragments(
    arena: &FragmentArena,
    frag_id: FragmentId,
    origin: [f32; 2],
    scroll_ctx: Option<(ViewId, [f32; 2])>,
    metas: &HashMap<NodeKey, NodeMeta>,
    out: &mut Vec<PaintNode>,
) {
    let frag = arena.get(frag_id);
    let x = origin[0];
    let y = origin[1];
    let w = frag.size.width.to_f64() as f32;
    let h = frag.size.height.to_f64() as f32;

    let Some(meta) = metas.get(&frag.node) else {
        for placed in frag.children.iter() {
            let cx = x + placed.offset.x.to_f64() as f32;
            let cy = y + placed.offset.y.to_f64() as f32;
            collect_fragments(arena, placed.fragment, [cx, cy], scroll_ctx, metas, out);
        }
        return;
    };

    let frame = [x, y, w, h];
    let (scroll_parent, local_frame) = match scroll_ctx {
        Some((pid, [ox, oy])) => (Some(pid), [x - ox, y - oy, w, h]),
        None => (None, frame),
    };

    let mut content_w = w;
    let mut content_h = h;
    if meta.kind == PaintKind::ScrollView {
        for placed in frag.children.iter() {
            let child = arena.get(placed.fragment);
            let right = placed.offset.x.to_f64() as f32 + child.size.width.to_f64() as f32;
            let bottom = placed.offset.y.to_f64() as f32 + child.size.height.to_f64() as f32;
            content_w = content_w.max(right);
            content_h = content_h.max(bottom);
        }
        if let Some(scroll) = frag.scroll {
            content_w = content_w.max(scroll.overflow.width.to_f64() as f32);
            content_h = content_h.max(scroll.overflow.height.to_f64() as f32);
        }
    }

    out.push(PaintNode {
        id: meta.id,
        kind: meta.kind,
        frame,
        local_frame,
        scroll_parent,
        content_size: [content_w, content_h],
        bg: meta.bg,
        border_color: meta.border_color,
        border_width: meta.border_width,
        radius: meta.radius,
        opacity: meta.opacity,
        pointer_events_none: meta.pointer_events_none,
        test_id: meta.test_id.clone(),
        text: meta.text.clone(),
        value: meta.value.clone(),
        placeholder: meta.placeholder.clone(),
        image_source: meta.image_source.clone(),
        text_color: meta.text_color,
        font_size: meta.font_size,
        font_weight: meta.font_weight,
        tabular_nums: meta.tabular_nums,
    });

    let next_scroll = if meta.kind == PaintKind::ScrollView {
        Some((meta.id, [x, y]))
    } else {
        scroll_ctx
    };
    for placed in frag.children.iter() {
        let cx = x + placed.offset.x.to_f64() as f32;
        let cy = y + placed.offset.y.to_f64() as f32;
        collect_fragments(arena, placed.fragment, [cx, cy], next_scroll, metas, out);
    }
}
