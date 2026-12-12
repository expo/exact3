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

fn grid_binding(b: &BindingsRow) -> bool {
    b.kind == BindingKind::Style && b.id == crate::vocab::StyleId::GridTemplateColumns as u16
}

/// The keyed forest publishes through the same mounted table as literal
/// templates. Nodes outside it hold their own bound choices.
pub fn grid_style_links(p: &Plan) -> (bool, bool) {
    let (mut choices, mut mounted) = (false, false);
    let span = exact_core_regions::template::interval(p);
    for node in p.nodes.iter() {
        for b in node
            .bindings
            .iter()
            .map(|id| p.binding(id))
            .filter(grid_binding)
        {
            let literal = crate::direct(p.code(b.expr), exact_plan::Opcode::Str).is_some();
            choices |= !literal;
            mounted |= literal || crate::regions::in_forest(p, span, node);
        }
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

pub(super) fn positioned_gaps<const SELECT: u32>(
    p: &Plan,
    links: crate::Links,
    boxes: &[exact_core::layout_seam::eligibility::BoxStyle],
    children: &[usize],
    layout_parent: impl Fn(usize) -> Option<usize>,
    mut gap: impl FnMut(&'static str),
) {
    use exact_core::layout_seam::eligibility::{paint_gaps, PositionedGap};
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
            gap("layout.positioned-viewport-geometry");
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
            PositionedGap::ViewportGeometry { .. } => "layout.positioned-viewport-geometry",
            PositionedGap::PaintOrder => paint_order_key::<SELECT>(links),
        };
        gap(key)
    });
}
