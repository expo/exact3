//! Shared build-time Tier-1 vs. Tier-2 inline text promotion predicate (`P11`, `P18`,
//! `LLP 1186.003` D1). Both Apple (`exact-apple-tool`) and Android (`android/hybrid/build.sh`)
//! consult this single table so Tier-1 apps stay at `0 B` of `exact-text` while apps authoring
//! Tier-2-only text features auto-promote with an exact node and property diagnostic.
use exact_kernel_style::StyleId as S;
use exact_plan::{BindingKind, Code, NodesId, Opcode, Operand, Plan, StrId};
use std::collections::BTreeSet;

/// One authored plan site that promotes a host build from Tier 1 (`0 B` `exact-text`)
/// to Tier 2 (`exact-text` + native shaper + glyph-line renderer; `LLP 1186.003` D1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tier2Promotion {
    pub node: u32,
    pub property: &'static str,
    pub reason: &'static str,
}

fn literal_string(plan: &Plan, expr: Code) -> Option<&str> {
    let [op, index @ .., ret] = plan.read_code(plan.code(expr)).0 else {
        return None;
    };
    if *op != Opcode::Str as u8 || *ret != Opcode::Return as u8 {
        return None;
    }
    Some(plan.str(StrId(u32::from_le_bytes(index.try_into().ok()?))))
}

fn pushes_str(plan: &Plan, code: Code, target: &str) -> bool {
    let bytes = &plan.code[code.offset as usize..(code.offset + code.len) as usize];
    let mut at = 0;
    while at < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[at]) else {
            return false;
        };
        at += 1;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if let (Operand::Str, Some(word)) = (operand, bytes.get(at..at + 4)) {
                let text = plan.str(StrId(u32::from_le_bytes(word.try_into().unwrap())));
                if text == target {
                    return true;
                }
            }
            at = at.saturating_add(width);
        }
    }
    false
}

fn is_inline_box_edge_style(id: u32) -> Option<&'static str> {
    Some(match id {
        x if x == S::PaddingTop as u32 => "padding_top",
        x if x == S::PaddingRight as u32 => "padding_right",
        x if x == S::PaddingBottom as u32 => "padding_bottom",
        x if x == S::PaddingLeft as u32 => "padding_left",
        x if x == S::MarginTop as u32 => "margin_top",
        x if x == S::MarginRight as u32 => "margin_right",
        x if x == S::MarginBottom as u32 => "margin_bottom",
        x if x == S::MarginLeft as u32 => "margin_left",
        x if x == S::BorderWidthTop as u32 => "border_width_top",
        x if x == S::BorderWidthRight as u32 => "border_width_right",
        x if x == S::BorderWidthBottom as u32 => "border_width_bottom",
        x if x == S::BorderWidthLeft as u32 => "border_width_left",
        _ => return None,
    })
}

fn svg_sites(plan: &Plan) -> BTreeSet<u32> {
    let roots: BTreeSet<u32> = plan
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            (n.node_type == exact_kernel_style::generated::NodeType::Svg as u8).then_some(i as u32)
        })
        .collect();
    if roots.is_empty() {
        return roots;
    }
    (0..plan.nodes.len() as u32)
        .filter(|id| {
            let mut at = Some(NodesId(*id));
            while let Some(cur) = at {
                if roots.contains(&cur.0) {
                    return true;
                }
                at = plan.node(cur).parent;
            }
            false
        })
        .collect()
}

/// Evaluates the per-feature Tier-2 build promotion predicate across `plan`, optionally
/// skipping vector subtree nodes in `skip_nodes` (or built-in `Svg` subtrees when `None`).
pub fn promotions_skipping(plan: &Plan, skip_nodes: Option<&BTreeSet<u32>>) -> Vec<Tier2Promotion> {
    let owned_svg;
    let skip = match skip_nodes {
        Some(set) => set,
        None => {
            owned_svg = svg_sites(plan);
            &owned_svg
        }
    };
    let mut out = Vec::new();
    for (i, n) in plan.nodes.iter().enumerate() {
        let node = i as u32;
        if skip.contains(&node) {
            continue;
        }
        let is_inline = n.bindings.iter().map(|id| plan.binding(id)).any(|b| {
            b.kind == BindingKind::Style
                && u32::from(b.id) == S::Display as u32
                && pushes_str(plan, b.expr, "inline")
        });
        for b in n.bindings.iter().map(|id| plan.binding(id)) {
            if b.kind != BindingKind::Style {
                continue;
            }
            let id = u32::from(b.id);
            if id == S::TextWrapStyle as u32 && literal_string(plan, b.expr) != Some("auto") {
                out.push(Tier2Promotion {
                    node,
                    property: "text_wrap_style",
                    reason: "CSS text-wrap: balance",
                });
            } else if id == S::WrapFlow as u32 {
                out.push(Tier2Promotion {
                    node,
                    property: "wrap_flow",
                    reason: "CSS exclusions wrap-flow",
                });
            } else if id == S::ShapeOutside as u32 {
                out.push(Tier2Promotion {
                    node,
                    property: "shape_outside",
                    reason: "CSS shapes shape-outside",
                });
            } else if id == S::ShapeMargin as u32 {
                out.push(Tier2Promotion {
                    node,
                    property: "shape_margin",
                    reason: "CSS shapes shape-margin",
                });
            } else if id == S::TextAlign as u32 && pushes_str(plan, b.expr, "justify") {
                out.push(Tier2Promotion {
                    node,
                    property: "text_align",
                    reason: "CSS text-align: justify",
                });
            } else if is_inline {
                if let Some(edge) = is_inline_box_edge_style(id) {
                    out.push(Tier2Promotion {
                        node,
                        property: edge,
                        reason: "non-atomic inline box edges",
                    });
                }
            }
        }
    }
    out
}

/// Evaluates the shared Tier-2 build promotion predicate for `plan`.
pub fn plan_tier2_text_promotions(plan: &Plan) -> Vec<Tier2Promotion> {
    promotions_skipping(plan, None)
}

/// Whether `plan` promotes to Tier-2 inline text (`LLP 1186.003` D1).
pub fn plan_needs_tier2_text(plan: &Plan) -> bool {
    !plan_tier2_text_promotions(plan).is_empty()
}

/// Formats a build diagnostic naming every plan node and property that promoted to Tier 2.
pub fn format_tier2_promotion_diagnostic(promotions: &[Tier2Promotion]) -> String {
    let sites: Vec<String> = promotions
        .iter()
        .map(|p| format!("{} on plan node {} ({})", p.property, p.node, p.reason))
        .collect();
    format!("Tier-2 inline text promoted by {}", sites.join(", "))
}
