//! Layout supplied by a view's semantic tag. The descriptor carries the kernel's
//! fixed defaults as implied rules, below the plan's style bindings.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::vocab::{NodeType, PropId, StyleId};
use exact_core::style_ir::{StyleOperand, StylePropId as P, StyleRule, StyleValue as V};
use exact_plan::{BindingKind, BindingsRow, NodesRow, Opcode, Plan, StrId};

fn literal<'p>(p: &'p Plan, b: &BindingsRow) -> Option<&'p str> {
    crate::direct(p.code(b.expr), Opcode::Str).map(|id| p.str(StrId(id)))
}

fn tag(b: &BindingsRow) -> bool {
    b.kind == BindingKind::Prop && b.id == PropId::SemanticTag as u16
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
        let Some(parent) = node.parent else {
            return Some(P::MARGIN_LEFT);
        };
        node = p.node(parent);
    }
}

/// A row participates only as a child of a table or of one of its groups.
fn table_row(p: &Plan, n: &NodesRow) -> bool {
    let parent =
        |n: &NodesRow| exact_core_regions::template::layout_parent(p, n).map(|id| p.node(id));
    let has = |n: &NodesRow, words: &[&str]| {
        n.node_type == NodeType::View as u8
            && n.bindings
                .iter()
                .map(|id| p.binding(id))
                .filter(tag)
                .any(|b| {
                    let mut found = false;
                    !crate::closed_words(p, &b, |v| found |= words.contains(&v)) || found
                })
    };
    parent(n).is_some_and(|group| {
        has(&group, &["table"])
            || has(&group, &["thead", "tbody", "tfoot"])
                && parent(&group).is_some_and(|table| has(&table, &["table"]))
    })
}

pub(super) fn inspect(p: &Plan, n: &NodesRow, missing: &mut impl FnMut(String, usize)) {
    for b in n.bindings.iter().map(|id| p.binding(id)).filter(tag) {
        let fixed = literal(p, &b);
        let mut check = |word: &str| {
            let prop = |id: PropId| {
                n.bindings
                    .iter()
                    .map(|id| p.binding(id))
                    .find(|b| b.kind == BindingKind::Prop && b.id == id as u16)
            };
            if word == "time" && prop(PropId::Datetime).is_some() {
                missing("value.prop.datetime".into(), 1);
            }
            if word == "textarea" && n.node_type == NodeType::TextInput as u8 {
                if let Some(rows) = prop(PropId::Rows) {
                    let ordinary = |v: exact_plan::Value| !matches!(v, exact_plan::Value::Number(n) if crate::vocab::f64_fract_is_zero(n) && n > 0. && n != 2.);
                    if !crate::literal_value(p, &rows).map_or_else(
                        || {
                            crate::code::closed_values(p, &rows, |v| ordinary(v).then_some(()))
                                .is_some()
                        },
                        ordinary,
                    ) {
                        missing("value.prop.rows".into(), 1);
                    }
                }
            }
            let refused = match word {
                "dialog" => cfg!(exact_native),
                _ if n.node_type != NodeType::View as u8 => false,
                "table" => true,
                "tr" => table_row(p, n),
                "dl" | "dd" | "th" | "td" => {
                    fixed.is_none()
                        || n.arm.is_some()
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
        Some("th" | "td") => {
            for side in [P::PAD_TOP, P::PAD_RIGHT, P::PAD_BOTTOM, P::PAD_LEFT] {
                implied(side, V::Length(64));
            }
        }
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
