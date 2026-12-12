use crate::support;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_plan::{BindingKind, BindingsRow, Plan};

/// The core operand for a schema style row, from the same table admission and mount read.
pub fn style_operand(id: crate::vocab::StyleId) -> Option<exact_core::style_ir::StylePropId> {
    let key = format!("style.{}", id.name());
    support::lookup(&key)
        .or_else(|| crate::terminal_style(&key))?
        .style()
}

/// Whether the whole table admits a schema style row and lowers nothing for it: a
/// declaration another host honours, which a product links no style for.
pub fn unread_style(id: crate::vocab::StyleId) -> bool {
    support::unread_row(id as u16).is_some()
        || matches!(
            support::lookup(&format!("style.{}", id.name())),
            Some(support::Lower::Metadata)
        )
}

/// The rows with no unit a plan declares, as the bits of [`UNREAD_ROWS`]: what the
/// plan's product selects of them. A product's links are made from its own plan, so a
/// plan that declares a row its product did not select is another plan than the
/// product's, and admission refuses it by the row's key.
pub fn unread_rows(p: &Plan) -> u32 {
    let styles = p.bindings.iter().filter(|b| b.kind == BindingKind::Style);
    styles.fold(0, |rows, b| rows | support::unread_row(b.id).unwrap_or(0))
}

/// Whether a selection or outline declaration already matches a plain native label.
/// Other styles have their own admission rules.
pub fn plain_text_style(p: &Plan, node: &exact_plan::NodesRow, b: &BindingsRow) -> Option<bool> {
    use crate::vocab::{NodeType, PropId};
    if b.kind != BindingKind::Style || !support::unread_style::<{ support::PLAIN_TEXT_NONE }>(b.id)
    {
        return None;
    }
    Some(
        node.node_type == NodeType::Text as u8
            && node.handlers.len == 0
            && crate::direct(p.code(b.expr), exact_plan::Opcode::Str)
                .is_some_and(|id| p.str(exact_plan::StrId(id)) == "none")
            && !node.bindings.iter().any(|id| {
                let prop = p.binding(id);
                prop.kind == BindingKind::Prop
                    && matches!(
                        PropId::from_wire(prop.id),
                        Some(
                            PropId::TabIndex | PropId::Href | PropId::Focusable | PropId::Autofocus
                        )
                    )
            }),
    )
}

fn grid_binding(b: &BindingsRow) -> bool {
    b.kind == BindingKind::Style && b.id == crate::vocab::StyleId::GridTemplateColumns as u16
}

/// Whether the node's arm can read the frame that owns its grid guard.
pub fn grid_guard_in_scope(
    p: &Plan,
    mut arm: Option<exact_plan::ArmsId>,
    owner: exact_plan::ArmsId,
) -> bool {
    for _ in 0..=exact_plan::MAX_SITE_DEPTH {
        let Some(id) = arm else { return false };
        // A slot fill renders in its caller's frame. Its carrier has no state.
        let mut fills = p.component_use_frames.iter().filter(|f| f.slot_arm == arm);
        if let Some(fill) = fills.next() {
            if fills.next().is_some() || p.component_defs.iter().any(|d| d.arm == id) {
                return false;
            }
            arm = p.component_use(fill.use_id).arm;
        } else if id == owner {
            // Only framed uses run the component's slot initializers.
            return p.component_uses.iter().enumerate().all(|(i, u)| {
                p.component_def(u.def).arm != owner
                    || p.def_frame(u.def).is_some()
                    || p.use_frame(exact_plan::ComponentUsesId(i as u32)).is_some()
            });
        } else {
            arm = p.region(p.arm(id).region).arm;
        }
    }
    false
}

/// Whether the plan has a bound grid choice and whether it needs a mounted
/// table. Literal templates and the keyed forest use the mounted table.
pub fn grid_style_links(p: &Plan) -> (bool, bool) {
    let (mut choices, mut mounted) = (false, false);
    for b in p.bindings.iter().filter(grid_binding) {
        let literal = crate::direct(p.code(b.expr), exact_plan::Opcode::Str).is_some();
        choices |= !literal;
        mounted |= literal;
    }
    if choices && !mounted {
        let span = exact_core_regions::template::interval(p);
        mounted = p.nodes.iter().any(|node| {
            node.bindings.iter().any(|id| grid_binding(&p.binding(id)))
                && crate::regions::in_forest(p, span, node)
        });
    }
    (choices, mounted)
}

/// Resolve IDs against the loaded plan. A product can receive the same words
/// at different offsets from the ones seen by the generator.
pub fn grid_templates<'a, const CHOICES: bool>(
    p: &'a Plan,
    b: &BindingsRow,
) -> impl Iterator<Item = (u32, &'a str)> + use<'a, CHOICES> {
    let mut templates = [None, None];
    if !grid_binding(b) {
        return templates.into_iter().flatten();
    }
    if let Some(id) = crate::direct(p.code(b.expr), exact_plan::Opcode::Str) {
        let word = p.str(exact_plan::StrId(id));
        templates[0] = b.expr.offset.checked_add(1).map(|offset| (offset, word));
    } else if CHOICES {
        let fixed = |&(_, word): &(u32, &str)| crate::theme::any_token(p, word).is_none();
        if let Some(arms) = crate::code::string_choice(p, b).filter(|arms| arms.iter().all(fixed)) {
            templates = arms.map(Some);
        }
    }
    templates.into_iter().flatten()
}

pub fn grid_template_id<const CHOICES: bool>(p: &Plan, b: &BindingsRow, word: &str) -> Option<u32> {
    grid_templates::<CHOICES>(p, b).find_map(|(id, s)| (s == word).then_some(id))
}

/// The fewest columns need the most rows. Every alternative must be linked.
pub fn grid_column_count<const CHOICES: bool>(
    p: &Plan,
    b: &BindingsRow,
    columns: fn(&str) -> Option<usize>,
) -> Option<usize> {
    let mut templates = grid_templates::<CHOICES>(p, b);
    let first = columns(templates.next()?.1)?;
    templates.try_fold(first, |count, (_, word)| Some(count.min(columns(word)?)))
}

pub(super) fn centered_caption<'a>(
    p: &Plan,
    button: usize,
    text: usize,
    literal: impl Fn(exact_plan::BindingsId) -> Option<&'a crate::translate::Binding>,
) -> bool {
    use crate::translate::Binding;
    use crate::vocab::{NodeType, StyleId};
    use exact_core::style_ir::{StylePropId as P, StyleValue as V};
    use exact_plan::NodesId;

    let button = NodesId(button as u32);
    let text = NodesId(text as u32);
    let caption = p.node(text);
    let inserts = |parent| parent == Some(button) || parent == Some(text);
    if caption.parent != Some(button)
        || caption.node_type != NodeType::Text as u8
        || p.regions.iter().any(|r| inserts(r.parent))
        || p.component_uses.iter().any(|u| inserts(u.parent))
        || p.component_slots.iter().any(|s| inserts(s.parent))
    {
        return false;
    }
    let mut aligned = false;
    for id in caption.bindings.iter() {
        let b = p.binding(id);
        if b.kind == BindingKind::Style && b.id == StyleId::TextAlign as u16 {
            aligned = b.written
                && matches!(
                    literal(id),
                    Some(Binding::Style(P::TEXT_ALIGN, V::Keyword(2)))
                );
        }
    }
    aligned
}

pub(super) fn solver_gaps(
    plan: &Plan,
    styles: Option<&crate::StyleUnit>,
    boxes: &[exact_core::layout_seam::eligibility::BoxStyle],
    parent: impl Fn(usize) -> Option<usize>,
    gap: impl FnMut(&'static str),
) {
    exact_core::layout_seam::eligibility::solver_gaps(
        boxes,
        parent,
        |node| {
            let grid = styles?.grid?;
            let binding = plan
                .node(exact_plan::NodesId(node as u32))
                .bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(grid_binding)
                .last()?;
            (grid.columns)(plan, &binding)
        },
        gap,
    );
}

/// Whether the plan declares a property consumed by extended text measurement.
pub fn measures_typography(plan: &Plan) -> bool {
    plan.bindings
        .iter()
        .any(|binding| typography_style(&binding))
}

pub(super) fn typography_style(b: &BindingsRow) -> bool {
    use crate::vocab::StyleId;
    b.kind == BindingKind::Style
        && [
            StyleId::LetterSpacing,
            StyleId::LineClamp,
            StyleId::WhiteSpace,
            StyleId::TextOverflow,
            StyleId::OverflowWrap,
            StyleId::Hyphens,
            StyleId::TextWrapStyle,
        ]
        .iter()
        .any(|&id| b.id == id as u16)
}

pub(super) fn stacking_style(b: &BindingsRow) -> bool {
    use crate::vocab::{PropId, StyleId};
    (b.kind == BindingKind::Style
        && [
            StyleId::ZIndex,
            StyleId::Opacity,
            StyleId::Translate,
            StyleId::Scale,
        ]
        .iter()
        .any(|&id| b.id == id as u16))
        || (b.kind == BindingKind::Prop
            && matches!(
                PropId::from_wire(b.id),
                Some(PropId::BackgroundMaterial | PropId::ButtonStyle)
            ))
}

pub(super) fn percent_block_offset<const SELECT: u32>(
    p: &Plan,
    b: &BindingsRow,
    style: Option<&crate::StyleUnit>,
) -> bool {
    use exact_core::style_ir::StyleValue;
    if b.kind != BindingKind::Style
        || ![
            crate::vocab::StyleId::Top as u16,
            crate::vocab::StyleId::Bottom as u16,
        ]
        .contains(&b.id)
    {
        return false;
    }
    let mut percent = false;
    let proven = crate::code::guarded_values::<SELECT>(p, b, |v| {
        let crate::Declaration::Set(value) = (style?.parse)(p, b, &v)? else {
            return Some(());
        };
        percent |= matches!(value, StyleValue::Percent(_))
            || matches!(value, StyleValue::Calc(v) if v.basis_points != 0);
        Some(())
    });
    proven.is_some() && percent
}

pub(super) fn paint_order_key<const SELECT: u32>(links: crate::Links) -> &'static str {
    if SELECT & links.property_mask & crate::PAINT_ORDER != 0 {
        "layout.positioned-paint-order"
    } else {
        "layout.positioned-paint-order-unlinked"
    }
}

pub fn needs_paint_order(counts: &crate::Counts) -> bool {
    [
        "layout.positioned-paint-order",
        "layout.image-paint-order",
        "node.Canvas",
        "style.z_index",
        "style.opacity",
        "style.translate",
        "style.scale",
        "prop.backgroundMaterial",
        "prop.buttonStyle",
    ]
    .iter()
    .any(|key| counts.contains_key(*key))
}

pub(super) fn binding_name(b: &BindingsRow) -> String {
    let (kind, rows) = match b.kind {
        BindingKind::Prop => ("prop", crate::catalog::PROPS),
        BindingKind::Style => ("style", crate::catalog::STYLES),
    };
    ordinal(kind, rows, b.id)
}

pub(super) fn ordinal(kind: &str, rows: &[(u16, &'static str)], id: u16) -> String {
    match crate::catalog::name(rows, id) {
        Some(name) => format!("{kind}.{name}"),
        None => format!("{kind}.unknown-{id}"),
    }
}

fn is_terminal_dialog(p: &Plan, links: crate::Links, declaration: exact_plan::NodesId) -> bool {
    links.style_column == Some(crate::StyleColumn::Terminal)
        && p.node(declaration).bindings.iter().any(|id| {
            let b = p.binding(id);
            b.kind == BindingKind::Prop
                && b.id == crate::vocab::PropId::SemanticTag as u16
                && matches!(
                    crate::code::Scan::default().literal(p.code(b.expr)).ok(),
                    Some(crate::code::Value::Str(s)) if p.str(s) == "dialog"
                )
        })
}

pub const POSITIONED_VIEWPORT_GEOMETRY: &str = "layout.positioned-viewport-geometry";

fn viewport_literal(p: &Plan, b: &BindingsRow) -> Option<exact_plan::Value> {
    let value = crate::literal_value(p, b)?;
    value
        .as_str()
        .and_then(|s| crate::theme::any_token(p, s))
        .is_none()
        .then_some(value)
}

fn plain_viewport_root(p: &Plan, id: exact_plan::NodesId) -> bool {
    use crate::vocab::{NodeType, PropId, StyleId};
    use exact_core::layout_seam::eligibility::viewport_edge;
    use exact_core::style_ir::{literal, StylePropId as P};
    let root = p.node(id);
    root.parent.is_none()
        && root.arm.is_none()
        && root.surface.is_none()
        && root.node_type == NodeType::View as u8
        && root.bindings.iter().all(|id| {
            let b = p.binding(id);
            // Tags can add margins or cell padding. A popover enters the top layer.
            if b.kind == BindingKind::Prop {
                return !matches!(
                    PropId::from_wire(b.id),
                    Some(PropId::SemanticTag | PropId::Popover)
                );
            }
            let Some(prop) = StyleId::from_bit(u32::from(b.id)).and_then(style_operand) else {
                return true;
            };
            if !viewport_edge(prop)
                && prop.limit().is_none()
                && !matches!(prop, P::DISPLAY | P::POSITION)
            {
                return true;
            }
            // The resolved box loses theme names and skips clears that remove earlier rules at mount.
            let Some(value) = viewport_literal(p, &b) else {
                return false;
            };
            let word = value.as_str();
            match prop {
                P::DISPLAY => word == Some("block"),
                P::POSITION => word == Some("static"),
                P::WIDTH | P::HEIGHT => {
                    word.and_then(|s| s.strip_suffix('%'))
                        .and_then(literal::basis_points)
                        == Some(10_000)
                }
                P::MAX_WIDTH | P::MAX_HEIGHT => false,
                _ if prop.border_style_side().is_some() => word.is_some_and(|s| {
                    literal::value_in(prop, literal::Literal::Str(s), None).is_some()
                }),
                _ => value.as_number() == Some(0.) || word == Some("0px"),
            }
        })
}

fn viewport_roots(p: &Plan, boxes: &[exact_core::layout_seam::eligibility::BoxStyle]) -> Vec<bool> {
    use crate::vocab::{PropId, StyleId};
    use exact_core::style_ir::{literal, StylePropId as P};
    // A descendant's block margin can collapse through its ancestors and move the
    // root. A region or component can supply different descendants on each mount.
    let mut fixed = vec![true; boxes.len()];
    let unproved = p.nodes.iter().filter_map(|n| {
        let parent = n.parent?;
        n.bindings
            .iter()
            .any(|id| {
                let b = p.binding(id);
                match b.kind {
                    BindingKind::Prop => b.id == PropId::SemanticTag as u16,
                    BindingKind::Style => match StyleId::from_bit(u32::from(b.id)) {
                        Some(StyleId::MarginTop | StyleId::MarginBottom) => true,
                        // A clear can remove a positioned ancestor that paint_gaps still sees.
                        Some(StyleId::PositionType) => viewport_literal(p, &b)
                            .and_then(|v| {
                                literal::value_in(
                                    P::POSITION,
                                    literal::Literal::Str(v.as_str()?),
                                    None,
                                )
                            })
                            .is_none(),
                        _ => false,
                    },
                }
            })
            .then_some(parent)
    });
    for parent in unproved
        .chain(p.regions.iter().filter_map(|r| r.parent))
        .chain(p.component_uses.iter().filter_map(|u| u.parent))
    {
        let mut at = Some(parent);
        while let Some(id) = at {
            if !core::mem::replace(&mut fixed[id.0 as usize], false) {
                break;
            }
            at = p.node(id).parent;
        }
    }
    for (i, candidate) in fixed.iter_mut().enumerate() {
        *candidate = *candidate
            && boxes[i].viewport_with_zero_minima()
            && plain_viewport_root(p, exact_plan::NodesId(i as u32));
    }
    fixed
}

pub(super) fn positioned_gaps<const SELECT: u32>(
    p: &Plan,
    links: crate::Links,
    boxes: &[exact_core::layout_seam::eligibility::BoxStyle],
    children: &[usize],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(&'static str),
) -> usize {
    use exact_core::layout_seam::eligibility::{paint_gaps, PositionedGap};
    let mut zero_minima = 0;
    let mut roots = None;
    paint_gaps(boxes, layout_parent, |node, reason| {
        let declaration = exact_plan::NodesId(node as u32);
        // Terminal and native modal dialogs are anchored against the viewport
        // out of flow, independent of the document root's containing block.
        if matches!(reason, PositionedGap::ViewportGeometry { .. })
            && (is_terminal_dialog(p, links, declaration)
                || crate::sites::dialog_block(p, &p.node(declaration)))
        {
            return;
        }
        if matches!(
            reason,
            PositionedGap::ViewportGeometry { constrained: true }
        ) {
            if SELECT & links.property_mask & crate::VIEWPORT_MINIMA != 0
                && p.node(declaration).parent.is_some_and(|id| {
                    roots.get_or_insert_with(|| viewport_roots(p, boxes))[id.0 as usize]
                })
            {
                zero_minima += 1;
                return;
            }
            gap(POSITIONED_VIEWPORT_GEOMETRY);
            return;
        }
        // Along a chain of only children a positioned box has no box outside its
        // parent to lie under.
        let window_children = SELECT & links.property_mask & crate::LISTS != 0
            && crate::lists::enabled(p, declaration)
            && p.regions
                .iter()
                .all(|region| region.parent == Some(declaration));
        // A region inside the window cannot create a sibling of its ancestors.
        if p.regions.is_empty() || window_children {
            let mut at = p.node(exact_plan::NodesId(node as u32)).parent;
            let mut depth = 0;
            while let Some(parent) = at {
                at = p.node(parent).parent;
                if at.is_some_and(|id| children[id.0 as usize] != 1) {
                    break;
                }
                if at.is_none() {
                    return;
                }
                depth += 1;
                if depth >= exact_core::layout_seam::MAX_LAYOUT_DEPTH {
                    break;
                }
            }
        }
        let key = match reason {
            PositionedGap::ViewportGeometry { .. } => POSITIONED_VIEWPORT_GEOMETRY,
            PositionedGap::PaintOrder => paint_order_key::<SELECT>(links),
        };
        gap(key)
    });
    zero_minima
}
