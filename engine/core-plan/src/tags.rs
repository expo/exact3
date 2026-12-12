//! Layout supplied by a view's semantic tag. The descriptor carries the kernel's
//! fixed defaults as implied rules, below the plan's style bindings.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::vocab::{NodeType, PropId, StyleId};
use exact_core::style_ir::{
    StyleIr, StyleOperand, StylePropId as P, StyleRule, StyleSite, StyleValue as V,
};
use exact_core::{CoreFault, SlotId, Turn};
use exact_plan::{BindingKind, BindingsRow, NodesId, NodesRow, Opcode, Plan, RegionKind, StrId};

fn literal<'p>(p: &'p Plan, b: &BindingsRow) -> Option<&'p str> {
    crate::direct(p.code(b.expr), Opcode::Str).map(|id| p.str(StrId(id)))
}

fn tag(b: &BindingsRow) -> bool {
    b.kind == BindingKind::Prop && b.id == PropId::SemanticTag as u16
}

/// Whether a generated product needs the implied margins on a region mount.
pub fn needs_conditional_descriptions(p: &Plan) -> bool {
    let span = exact_core_regions::template::interval(p);
    p.nodes.iter().any(|n| {
        n.node_type == NodeType::View as u8
            && n.bindings
                .iter()
                .map(|id| p.binding(id))
                .any(|b| tag(&b) && matches!(literal(p, &b), Some("dl" | "dd")))
            && crate::sites::in_region(p, n, span)
    })
}

fn conditional_scope(p: &Plan, n: &NodesRow) -> bool {
    if n.arm
        .is_some_and(|a| p.region(p.arm(a).region).kind != RegionKind::When)
    {
        return false;
    }
    // A shared body can inherit a different font or direction at each use.
    let mut arm = n.arm;
    while let Some(a) = arm {
        let id = p.arm(a).region;
        if p.is_component_region(id) {
            return false;
        }
        arm = p.region(id).arm;
    }
    !core::iter::successors(crate::sites::enclosing_row(p, n), |&id| {
        crate::sites::enclosing(p, id)
    })
    .any(|id| p.node(id).node_type == NodeType::List as u8)
}

/// The inline start side of a description whose inherited direction is fixed.
fn inline_start(p: &Plan, n: &NodesRow) -> Option<P> {
    let mut node = *n;
    loop {
        if let Some(b) = node
            .bindings
            .iter()
            .map(|id| p.binding(id))
            .filter(|b| b.kind == BindingKind::Style && b.id == StyleId::Direction as u16)
            .last()
        {
            return match literal(p, &b)? {
                "ltr" => Some(P::MARGIN_LEFT),
                "rtl" => Some(P::MARGIN_RIGHT),
                _ => None,
            };
        }
        let Some(parent) = crate::sites::enclosing_row(p, &node) else {
            return Some(P::MARGIN_LEFT);
        };
        node = p.node(parent);
    }
}

pub(super) fn inspect<const SELECT: u32>(
    p: &Plan,
    n: &NodesRow,
    mask: u32,
    in_region: &mut impl FnMut(NodesRow) -> bool,
    missing: &mut impl FnMut(String, usize),
) {
    for b in n.bindings.iter().map(|id| p.binding(id)).filter(tag) {
        let fixed = literal(p, &b);
        let mut check = |word: &str| {
            let prop = |id: PropId| {
                n.bindings
                    .iter()
                    .map(|id| p.binding(id))
                    .find(|b| b.kind == BindingKind::Prop && b.id == id as u16)
            };
            if word == "textarea" && n.node_type == NodeType::TextInput as u8 {
                let _ = prop(PropId::Rows);
            }
            let refused = match word {
                _ if n.node_type != NodeType::View as u8 => false,
                "table" | "caption" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" => {
                    fixed.is_none()
                }
                "dl" | "dd" => {
                    fixed.is_none()
                        || in_region(*n)
                            && (SELECT & mask & crate::CONDITIONAL_DESCRIPTIONS == 0
                                || !conditional_scope(p, n))
                        || word == "dd" && inline_start(p, n).is_none()
                }
                _ => false,
            };
            if refused {
                missing(format!("value.prop.semanticTag.{word}"), 1);
            }
        };
        if let Some(word) = fixed {
            check(word);
        } else if !crate::closed_words(p, &b, check) {
            missing("value.prop.semanticTag".into(), 1);
        }
    }
}

pub(super) fn mount(p: &Plan, turn: &mut Turn<'_>, node: SlotId) -> Result<(), CoreFault> {
    let id = turn.declaration(node).ok_or(CoreFault::InvalidPlan)?;
    let row = p.node(NodesId(id));
    if row.node_type != NodeType::View as u8 {
        return Ok(());
    }
    let mut rules = vec![StyleRule::initial_content_box()];
    defaults(p, &row, &mut rules);
    turn.set_layout_style(node, StyleSite::new(StyleIr::compile(&rules)?))
}

pub(super) fn defaults(p: &Plan, n: &NodesRow, rules: &mut Vec<StyleRule>) {
    if n.node_type != NodeType::View as u8 {
        return;
    }
    let Some(b) = n.bindings.iter().map(|id| p.binding(id)).filter(tag).last() else {
        return;
    };
    let mut implied = |property, value| {
        rules.push(StyleRule {
            selector: Default::default(),
            specificity: 0,
            order: rules.len() as u32,
            property,
            operand: StyleOperand::Implied(value),
        })
    };
    match literal(p, &b) {
        Some("dl") => {
            for side in [P::MARGIN_TOP, P::MARGIN_BOTTOM] {
                implied(side, V::Em(1f32.to_bits()));
            }
        }
        Some("dd") => {
            if let Some(side) = inline_start(p, n) {
                implied(side, V::Length(40 * 64));
            }
        }
        _ => {}
    }
}
