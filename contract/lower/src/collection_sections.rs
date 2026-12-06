//! Multi-section virtualized `list` lowering (`LLP 1216.000` D5 §7).
//!
//! When a `list(virtualized=true)` contains headers, footers, conditional empty/loading/error
//! blocks, or multiple keyed `for` loops alongside at least one `for`, lower the sections into
//! a single synthesized `RegionKind::Each` over a flat section-tagged row list so every host's
//! single-`Each` virtualizer (`runner`, `web`, Apple, Android) virtualizes all sections in one
//! unified scrollport with zero runtime format changes.

use crate::expr;
use crate::{style_row, LowerError, Lowerer, IMPLIED};
use contract_syntax::Node;
use contract_types::{Ref, Scope, Ty};
use exact_kernel::{NodeType, StyleId};
use exact_plan::asm::Asm;
use exact_plan::{ArmsId, NodesId, Opcode, RegionKind, Stdlib, TypeKind, TypesId, Value};

enum SectionArm<'a> {
    Static {
        tag: u32,
        nodes: &'a [Node],
    },
    Each {
        tag: u32,
        field_index: u16,
        var: &'a str,
        index: Option<&'a str>,
        item_ty: Ty,
        body: &'a [Node],
    },
    MatchSome {
        tag: u32,
        field_index: u16,
        var: &'a str,
        item_ty: Ty,
        body: &'a [Node],
    },
}

/// Whether a `list(virtualized=true)` child list uses multi-section synthesis (as opposed to
/// the zero-overhead direct single-`for` fast path).
pub(crate) fn needs_section_synthesis(
    tag: &str,
    attrs: &[contract_syntax::Attr],
    children: &[Node],
) -> bool {
    let virtualized = tag == "list"
        && attrs.iter().any(|a| {
            a.name == "virtualized" && matches!(a.value, contract_syntax::Expr::Bool(true, _))
        });
    virtualized && !matches!(children, [Node::Each { .. }])
}

impl Lowerer<'_> {
    /// Lower a multi-section virtualized `list`'s children into a single `RegionKind::Each`
    /// with one block flow root, switching on section tags inside each row.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_virtualized_sections(
        &mut self,
        children: &[Node],
        parent: NodesId,
        arm: Option<ArmsId>,
        scope: &Scope,
        locals: u16,
        parent_tag: &str,
    ) -> Result<(), LowerError> {
        let mut payload_tys: Vec<(String, Ty, TypesId)> = Vec::new();
        let mut section_arms: Vec<SectionArm<'_>> = Vec::new();
        let mut next_tag: u32 = 0;

        // First pass: collect payload option fields for each `for` and `match` section.
        let mut node_plan: Vec<(usize, u32, Option<(u16, Ty)>)> = Vec::new();
        for (ci, child) in children.iter().enumerate() {
            match child {
                Node::Each {
                    var,
                    index,
                    list,
                    body,
                    ..
                } => {
                    let list_ty = contract_types::infer(list, scope, &self.types.shapes)
                        .unwrap_or(Ty::List(Box::new(Ty::Unknown)));
                    let item_ty = match list_ty {
                        Ty::List(t) | Ty::BoundedList(t, _) => *t,
                        _ => Ty::Unknown,
                    };
                    let field_idx = 3 + payload_tys.len() as u16;
                    let opt_ty = self.ty_id(&Ty::Option(Box::new(item_ty.clone())))?;
                    payload_tys.push((format!("_v{}", payload_tys.len()), item_ty.clone(), opt_ty));
                    let tag = next_tag;
                    next_tag += 1;
                    node_plan.push((ci, tag, Some((field_idx, item_ty.clone()))));
                    section_arms.push(SectionArm::Each {
                        tag,
                        field_index: field_idx,
                        var,
                        index: index.as_deref(),
                        item_ty,
                        body,
                    });
                }
                Node::Element { .. } => {
                    let tag = next_tag;
                    next_tag += 1;
                    node_plan.push((ci, tag, None));
                    section_arms.push(SectionArm::Static {
                        tag,
                        nodes: std::slice::from_ref(child),
                    });
                }
                Node::When {
                    then, otherwise, ..
                } => {
                    let tag = next_tag;
                    next_tag += 2;
                    node_plan.push((ci, tag, None));
                    if !then.is_empty() {
                        section_arms.push(SectionArm::Static { tag, nodes: then });
                    }
                    if !otherwise.is_empty() {
                        section_arms.push(SectionArm::Static {
                            tag: tag + 1,
                            nodes: otherwise,
                        });
                    }
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    ..
                } => {
                    let sub_ty = contract_types::infer(subject, scope, &self.types.shapes)
                        .unwrap_or(Ty::Option(Box::new(Ty::Unknown)));
                    let item_ty = match sub_ty {
                        Ty::Option(t) => *t,
                        _ => Ty::Unknown,
                    };
                    let field_idx = 3 + payload_tys.len() as u16;
                    let opt_ty = self.ty_id(&Ty::Option(Box::new(item_ty.clone())))?;
                    payload_tys.push((format!("_v{}", payload_tys.len()), item_ty.clone(), opt_ty));
                    let tag = next_tag;
                    next_tag += 2;
                    node_plan.push((ci, tag, Some((field_idx, item_ty.clone()))));
                    if !some.1.is_empty() {
                        section_arms.push(SectionArm::MatchSome {
                            tag,
                            field_index: field_idx,
                            var: &some.0,
                            item_ty,
                            body: &some.1,
                        });
                    }
                    if !none.is_empty() {
                        section_arms.push(SectionArm::Static {
                            tag: tag + 1,
                            nodes: none,
                        });
                    }
                }
                Node::Use { .. } | Node::Children { .. } => {}
            }
        }

        // Build the synthetic record type `{ _s: number, _k: string, _i: number, _v0: T0?, ... }`.
        let num_id = self.b.primitive(TypeKind::Number);
        let str_id = self.b.primitive(TypeKind::String);
        let mut fields: Vec<(&str, TypesId)> = vec![("_s", num_id), ("_k", str_id), ("_i", num_id)];
        for (fname, _, tid) in &payload_tys {
            fields.push((fname.as_str(), *tid));
        }
        let rec_name = format!("__ListSectionRow_{}", self.synth_handlers);
        self.synth_handlers += 1;
        let row_ty_id = self.b.record(&rec_name, &fields);
        let payload_count = payload_tys.len();

        // Emit bytecode for the flattened section-tagged list.
        let mut asm = Asm::new();
        let mut cur_locals = locals;
        asm.list(0);
        for (ci, tag, payload) in &node_plan {
            match &children[*ci] {
                Node::Each {
                    var,
                    index,
                    list,
                    key,
                    span,
                    ..
                } => {
                    let (field_idx, item_ty) = payload.as_ref().expect("each payload");
                    let slot_offset = (*field_idx - 3) as usize;
                    let _ = expr::compile(self, &mut asm, list, scope, &mut cur_locals)?;
                    let end = asm.label();
                    asm.each_item(Opcode::Map, end);
                    let item_local = crate::next_local(&mut cur_locals, *span)?;
                    let idx_local = crate::next_local(&mut cur_locals, *span)?;
                    let mut inner = scope.clone();
                    let mut frame = vec![(
                        var.clone(),
                        Ref::Local(u32::from(item_local)),
                        item_ty.clone(),
                    )];
                    if let Some(idx_name) = index {
                        frame.push((
                            idx_name.clone(),
                            Ref::Local(u32::from(idx_local)),
                            Ty::Number,
                        ));
                    }
                    inner.push(frame);
                    // Record fields: _s, _k, _i, _v0..
                    asm.number(f64::from(*tag));
                    let prefix = self.b.str(&format!("e{tag}:"));
                    asm.str(prefix);
                    let key_ty = expr::compile(self, &mut asm, key, &inner, &mut cur_locals)?;
                    if !key_ty.is_string() {
                        asm.call(Stdlib::ToString);
                    }
                    asm.simple(Opcode::Concat);
                    asm.load_local(idx_local);
                    for p in 0..payload_count {
                        if p == slot_offset {
                            asm.load_local(item_local);
                            asm.simple(Opcode::Some);
                        } else {
                            asm.simple(Opcode::None);
                        }
                    }
                    asm.record(row_ty_id);
                    cur_locals -= 2;
                    asm.place(end);
                    asm.call(Stdlib::Concat);
                }
                Node::Element { .. } => {
                    asm.number(f64::from(*tag));
                    let k = self.b.str(&format!("s{tag}"));
                    asm.str(k);
                    asm.number(0.0);
                    for _ in 0..payload_count {
                        asm.simple(Opcode::None);
                    }
                    asm.record(row_ty_id);
                    asm.list(1);
                    asm.call(Stdlib::Concat);
                }
                Node::When {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    let _ = expr::compile(self, &mut asm, cond, scope, &mut cur_locals)?;
                    let else_lbl = asm.label();
                    let end_lbl = asm.label();
                    asm.jump_if_false(else_lbl);
                    if !then.is_empty() {
                        asm.number(f64::from(*tag));
                        let k = self.b.str(&format!("wt{tag}"));
                        asm.str(k);
                        asm.number(0.0);
                        for _ in 0..payload_count {
                            asm.simple(Opcode::None);
                        }
                        asm.record(row_ty_id);
                        asm.list(1);
                    } else {
                        asm.list(0);
                    }
                    asm.jump(end_lbl);
                    asm.place(else_lbl);
                    if !otherwise.is_empty() {
                        asm.number(f64::from(*tag + 1));
                        let k = self.b.str(&format!("we{}", tag + 1));
                        asm.str(k);
                        asm.number(0.0);
                        for _ in 0..payload_count {
                            asm.simple(Opcode::None);
                        }
                        asm.record(row_ty_id);
                        asm.list(1);
                    } else {
                        asm.list(0);
                    }
                    asm.place(end_lbl);
                    asm.call(Stdlib::Concat);
                }
                Node::Match {
                    subject,
                    some,
                    none,
                    span,
                    ..
                } => {
                    let (field_idx, _) = payload.as_ref().expect("match payload");
                    let slot_offset = (*field_idx - 3) as usize;
                    let _ = expr::compile(self, &mut asm, subject, scope, &mut cur_locals)?;
                    let none_lbl = asm.label();
                    let end_lbl = asm.label();
                    asm.jump_if_none(none_lbl);
                    asm.simple(Opcode::Unwrap);
                    asm.bind_local();
                    let val_local = crate::next_local(&mut cur_locals, *span)?;
                    if !some.1.is_empty() {
                        asm.number(f64::from(*tag));
                        let k = self.b.str(&format!("ms{tag}"));
                        asm.str(k);
                        asm.number(0.0);
                        for p in 0..payload_count {
                            if p == slot_offset {
                                asm.load_local(val_local);
                                asm.simple(Opcode::Some);
                            } else {
                                asm.simple(Opcode::None);
                            }
                        }
                        asm.record(row_ty_id);
                        asm.list(1);
                    } else {
                        asm.list(0);
                    }
                    cur_locals -= 1;
                    asm.drop_local();
                    asm.jump(end_lbl);
                    asm.place(none_lbl);
                    asm.simple(Opcode::Pop);
                    if !none.is_empty() {
                        asm.number(f64::from(*tag + 1));
                        let k = self.b.str(&format!("mn{}", tag + 1));
                        asm.str(k);
                        asm.number(0.0);
                        for _ in 0..payload_count {
                            asm.simple(Opcode::None);
                        }
                        asm.record(row_ty_id);
                        asm.list(1);
                    } else {
                        asm.list(0);
                    }
                    asm.place(end_lbl);
                    asm.call(Stdlib::Concat);
                }
                Node::Use { .. } | Node::Children { .. } => {}
            }
        }
        let subject_code = self.b.code(asm);

        // Key bytecode: `LoadItem(0); Field(1)`.
        let mut key_asm = Asm::new();
        key_asm.load_item(0);
        key_asm.field(1);
        let key_code = self.b.code(key_asm);

        let (_region, arms) = self.b.region(
            RegionKind::Each,
            Some(parent),
            arm,
            0,
            subject_code,
            key_code,
            1,
        );
        let each_arm = arms[0];

        // Single flow-root View wrapper inside the Each arm.
        let display_block = self.fixed(true, "block");
        let wrapper = self.b.node(
            NodeType::View as u8,
            None,
            Some(each_arm),
            0,
            &[style_row(StyleId::Display, display_block, IMPLIED)],
            &[],
            None,
        );

        let mut each_scope = scope.clone();
        each_scope.push_region(None);

        let unit_key = self.b.constant(&Value::Unit);
        for (order, sec) in section_arms.into_iter().enumerate() {
            let tag = match &sec {
                SectionArm::Static { tag, .. }
                | SectionArm::Each { tag, .. }
                | SectionArm::MatchSome { tag, .. } => *tag,
            };
            let mut cond_asm = Asm::new();
            cond_asm.load_item(0);
            cond_asm.field(0);
            cond_asm.number(f64::from(tag));
            cond_asm.simple(Opcode::Eq);
            let cond_code = self.b.code(cond_asm);
            let (_wr, warms) = self.b.region(
                RegionKind::When,
                Some(wrapper),
                Some(each_arm),
                order as u32,
                cond_code,
                unit_key,
                2,
            );
            let mut when_scope = each_scope.clone();
            when_scope.push_none();

            match sec {
                SectionArm::Static { nodes, .. } => {
                    self.nodes(
                        nodes,
                        None,
                        Some(warms[0]),
                        &when_scope,
                        locals,
                        Some(parent_tag),
                    )?;
                }
                SectionArm::Each {
                    field_index,
                    var,
                    index,
                    item_ty,
                    body,
                    ..
                } => {
                    // Unwrap `_v{e}` via `RegionKind::Match` so `var` is bound cleanly at depth 0.
                    let mut val_asm = Asm::new();
                    val_asm.load_item(1);
                    val_asm.field(field_index);
                    let val_code = self.b.code(val_asm);
                    let (_mr, marms) = self.b.region(
                        RegionKind::Match,
                        None,
                        Some(warms[0]),
                        0,
                        val_code,
                        unit_key,
                        2,
                    );
                    let mut item_scope = when_scope.clone();
                    item_scope.push_region(Some((var.to_owned(), Ref::Bound(0), item_ty)));
                    if let Some(idx_name) = index {
                        let mut idx_asm = Asm::new();
                        idx_asm.load_item(2);
                        idx_asm.field(2);
                        idx_asm.simple(Opcode::Some);
                        let idx_code = self.b.code(idx_asm);
                        let (_ir, iarms) = self.b.region(
                            RegionKind::Match,
                            None,
                            Some(marms[0]),
                            0,
                            idx_code,
                            unit_key,
                            2,
                        );
                        let mut idx_scope = item_scope.clone();
                        idx_scope.push_region(Some((
                            idx_name.to_owned(),
                            Ref::Bound(0),
                            Ty::Number,
                        )));
                        self.nodes(
                            body,
                            None,
                            Some(iarms[0]),
                            &idx_scope,
                            locals,
                            Some(parent_tag),
                        )?;
                    } else {
                        self.nodes(
                            body,
                            None,
                            Some(marms[0]),
                            &item_scope,
                            locals,
                            Some(parent_tag),
                        )?;
                    }
                }
                SectionArm::MatchSome {
                    field_index,
                    var,
                    item_ty,
                    body,
                    ..
                } => {
                    let mut val_asm = Asm::new();
                    val_asm.load_item(1);
                    val_asm.field(field_index);
                    let val_code = self.b.code(val_asm);
                    let (_mr, marms) = self.b.region(
                        RegionKind::Match,
                        None,
                        Some(warms[0]),
                        0,
                        val_code,
                        unit_key,
                        2,
                    );
                    let mut item_scope = when_scope.clone();
                    item_scope.push_region(Some((var.to_owned(), Ref::Bound(0), item_ty)));
                    self.nodes(
                        body,
                        None,
                        Some(marms[0]),
                        &item_scope,
                        locals,
                        Some(parent_tag),
                    )?;
                }
            }
        }
        Ok(())
    }
}
