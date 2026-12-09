//! Lowering of multi-arm exhaustive view `match` (`Node::MatchArms`), shared view
//! `Node::Let` (`sharing.rs`-style unsettled derives), and lexical `Node::WithStyle`
//! (`LLP 1223.001` D2, D5, D6).

use crate::{err, expr, LowerError, Lowerer};
use contract_syntax::ast::vnext::{MatchPattern, OutcomeSubject};
use contract_syntax::{Attr, Expr, Node, Span, ViewMatchArm};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::{ArmsId, Code, DerivesId, NodesId, Opcode, RegionKind, Value};

/// Inherited/contextual properties applied to immediate child containers by `with style(...)`.
const CONTAINER_INHERITED: &[&str] = &["color-scheme", "direction"];

/// Inherited typography/tint properties applied to text-bearing tags and native controls by `with style(...)`.
const TEXT_CONTROL_INHERITED: &[&str] = &[
    "color",
    "font-size",
    "font-weight",
    "font-family",
    "font-style",
    "line-height",
    "letter-spacing",
    "text-align",
    "accent-color",
];

/// Text-bearing tags and native controls that receive typography/tint defaults from `with style(...)`.
const TEXT_AND_CONTROL_TAGS: &[&str] = &[
    "text", "p", "strong", "em", "time", "button", "link", "input", "textarea", "select",
    "progress",
];

/// Inline text run tags where `color-scheme` is forbidden under a paragraph parent (`nodes.rs:301-311`).
const INLINE_TEXT_RUN_TAGS: &[&str] = &["text", "strong", "em", "time"];
const PARAGRAPH_PARENTS: &[&str] = &["text", "p", "strong", "em", "time"];

/// Resolved subject representation for lowering `Node::MatchArms` / `Stmt::MatchArms` / `Expr::EnumMatch`.
pub(crate) enum MatchSubject {
    /// Unshadowed root/lifted resource (`is_mutation = false`).
    Resource {
        index: usize,
        ok_ty: Ty,
        gate: Option<Expr>,
    },
    /// Unshadowed root/lifted mutation (`is_mutation = true`).
    Mutation { index: usize, ok_ty: Ty },
    /// Declared payload-bearing tagged enum.
    TaggedEnum { name: String },
    /// String-vocabulary `enum<...>`.
    StringEnum,
}

/// Classify a multi-arm `match` subject for lowering.
pub(crate) fn classify_subject(
    l: &Lowerer<'_>,
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    scope: &Scope,
    span: Span,
) -> Result<MatchSubject, LowerError> {
    if let Some(o) = outcome {
        if o.is_mutation {
            let Some((Ref::Mutation(i), ty)) = scope.lookup(&o.name) else {
                return err(
                    "lower-match-subject",
                    format!("outcome subject `{}` is not a mutation in scope", o.name),
                    span,
                );
            };
            let ok_ty = match ty {
                Ty::Option(inner) => (**inner).clone(),
                _ => Ty::Unknown,
            };
            return Ok(MatchSubject::Mutation {
                index: i as usize,
                ok_ty,
            });
        } else {
            let Some((Ref::Resource(i), _)) = scope.lookup(&o.name) else {
                return err(
                    "lower-match-subject",
                    format!("outcome subject `{}` is not a resource in scope", o.name),
                    span,
                );
            };
            let ok_ty =
                contract_types::infer(subject, scope, &l.types.shapes).map_err(|e| LowerError {
                    id: e.id,
                    message: e.message,
                    span: e.span,
                })?;
            return Ok(MatchSubject::Resource {
                index: i as usize,
                ok_ty,
                gate: o.gate.as_deref().cloned(),
            });
        }
    }
    let subj_ty =
        contract_types::infer(subject, scope, &l.types.shapes).map_err(|e| LowerError {
            id: e.id,
            message: e.message,
            span: e.span,
        })?;
    match subj_ty {
        Ty::TaggedEnum(name) => Ok(MatchSubject::TaggedEnum { name }),
        Ty::Enum(_) => Ok(MatchSubject::StringEnum),
        other => err(
            "lower-match-subject",
            format!("exhaustive `match` needs a declared `enum`, string `enum<...>`, or outcome, given `{other}`"),
            subject.span(),
        ),
    }
}

fn emit_str_lits_or(l: &mut Lowerer<'_>, asm: &mut Asm, slot: u16, lits: &[String]) {
    let sid = l.b.str(&lits[0]);
    asm.load_local(slot);
    asm.str(sid);
    asm.simple(Opcode::Eq);
    if lits.len() == 1 {
        return;
    }
    let else_lbl = asm.label();
    let done_lbl = asm.label();
    asm.jump_if_false(else_lbl);
    asm.bool(true);
    asm.jump(done_lbl);
    asm.place(else_lbl);
    emit_str_lits_or(l, asm, slot, &lits[1..]);
    asm.place(done_lbl);
}

/// Emit bytecode leaving a `bool` on top of the stack indicating whether `pattern` matches `kind`.
/// For `TaggedEnum`/`StringEnum`, `load_subject` emits bytecode pushing the subject value onto the stack.
pub(crate) fn emit_pattern_cond(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    kind: &MatchSubject,
    pattern: &MatchPattern,
    scope: &Scope,
    locals: &mut u16,
    load_subject: &mut dyn FnMut(
        &mut Lowerer<'_>,
        &mut Asm,
        &Scope,
        &mut u16,
    ) -> Result<(), LowerError>,
) -> Result<(), LowerError> {
    match pattern {
        MatchPattern::Wildcard => {
            asm.bool(true);
            Ok(())
        }
        MatchPattern::StrLits(lits) => {
            if lits.is_empty() {
                asm.bool(false);
                return Ok(());
            }
            if lits.len() == 1 {
                load_subject(l, asm, scope, locals)?;
                let sid = l.b.str(&lits[0]);
                asm.str(sid);
                asm.simple(Opcode::Eq);
                return Ok(());
            }
            // Bind the subject once and emit strictly nested 1-to-1 SCNF value diamonds
            // (`s == l_0 ? true : (s == l_1 ? true : ... : s == l_{n-1})`) so every
            // `JumpIfFalse` pairs with one `Jump` (`LLP 1228.001` D3.1).
            load_subject(l, asm, scope, locals)?;
            asm.bind_local();
            let slot = *locals;
            *locals += 1;
            emit_str_lits_or(l, asm, slot, lits);
            *locals -= 1;
            asm.drop_local();
            Ok(())
        }
        MatchPattern::Variant { variant, .. } => match kind {
            MatchSubject::TaggedEnum { .. } => {
                load_subject(l, asm, scope, locals)?;
                asm.field(0);
                let sid = l.b.str(variant);
                asm.str(sid);
                asm.simple(Opcode::Eq);
                Ok(())
            }
            MatchSubject::Resource { index, gate, .. } => {
                let res_id = l.resources[*index];
                match variant.as_str() {
                    "Pending" => {
                        asm.pending_resource(res_id);
                    }
                    "Failed" => {
                        asm.failed_resource(res_id);
                    }
                    "Idle" => match gate {
                        Some(g) => {
                            expr::compile(l, asm, g, scope, locals)?;
                            asm.simple(Opcode::Not);
                        }
                        None => {
                            asm.bool(false);
                        }
                    },
                    "Ok" => {
                        asm.pending_resource(res_id);
                        asm.simple(Opcode::Not);
                        emit_and_then(asm, |asm| {
                            asm.failed_resource(res_id);
                            asm.simple(Opcode::Not);
                            if let Some(g) = gate {
                                emit_and_then(asm, |asm| {
                                    expr::compile(l, asm, g, scope, locals).map(|_| ())
                                })?;
                            }
                            Ok(())
                        })?;
                    }
                    _ => {
                        asm.bool(false);
                    }
                }
                Ok(())
            }
            MatchSubject::Mutation { index, .. } => {
                let mut_id = l.mutations[*index];
                let slot_id = l.mutation_slots[*index];
                match variant.as_str() {
                    "Pending" => {
                        asm.pending_mutation(mut_id);
                    }
                    "Failed" => {
                        asm.failed_mutation(mut_id);
                    }
                    "Ok" => {
                        asm.pending_mutation(mut_id);
                        asm.simple(Opcode::Not);
                        emit_and_then(asm, |asm| {
                            asm.failed_mutation(mut_id);
                            asm.simple(Opcode::Not);
                            emit_and_then(asm, |asm| {
                                emit_slot_is_some(asm, slot_id);
                                Ok(())
                            })
                        })?;
                    }
                    "Idle" => {
                        asm.pending_mutation(mut_id);
                        asm.simple(Opcode::Not);
                        emit_and_then(asm, |asm| {
                            asm.failed_mutation(mut_id);
                            asm.simple(Opcode::Not);
                            emit_and_then(asm, |asm| {
                                emit_slot_is_some(asm, slot_id);
                                asm.simple(Opcode::Not);
                                Ok(())
                            })
                        })?;
                    }
                    _ => {
                        asm.bool(false);
                    }
                }
                Ok(())
            }
            MatchSubject::StringEnum => {
                asm.bool(false);
                Ok(())
            }
        },
    }
}

/// Short-circuit `AND` assuming LHS bool is on top of the stack.
fn emit_and_then(
    asm: &mut Asm,
    rhs: impl FnOnce(&mut Asm) -> Result<(), LowerError>,
) -> Result<(), LowerError> {
    let f = asm.label();
    let end = asm.label();
    asm.jump_if_false(f);
    rhs(asm)?;
    asm.jump(end);
    asm.place(f);
    asm.bool(false);
    asm.place(end);
    Ok(())
}

/// Emit `bool` on stack: `true` if `slot_id` holds `Some(_)`, `false` if `None`.
fn emit_slot_is_some(asm: &mut Asm, slot_id: exact_plan::SlotsId) {
    asm.load_slot(slot_id);
    let is_none = asm.label();
    let done = asm.label();
    asm.jump_if_none(is_none);
    asm.simple(Opcode::Pop);
    asm.bool(true);
    asm.jump(done);
    asm.place(is_none);
    asm.simple(Opcode::Pop);
    asm.bool(false);
    asm.place(done);
}

/// Guarded `Opcode::Unwrap` of an `Option<ty>` on top of the stack with a zero fallback (`LLP 1223.001` D6).
pub(crate) fn emit_guarded_unwrap(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    inner_ty: &Ty,
) -> Result<(), LowerError> {
    let is_none = asm.label();
    let done = asm.label();
    asm.jump_if_none(is_none);
    asm.simple(Opcode::Unwrap);
    asm.jump(done);
    asm.place(is_none);
    asm.simple(Opcode::Pop);
    crate::tagged_enums::emit_zero(l, asm, inner_ty)?;
    asm.place(done);
    Ok(())
}

/// Descriptor of one payload value bound by a `MatchPattern::Variant` arm.
pub(crate) enum ArmBindingSource {
    /// Evaluate the match subject (`Ok(v)` on resource — works for both root and route-lifted `each` resources).
    Subject,
    /// Guarded unwrap of a mutation slot (`Ok(v)` on mutation).
    MutationOk(usize),
    /// Guarded unwrap of `failure(resource)` (`Failed(err)` on resource).
    ResourceFailure(usize),
    /// Guarded unwrap of `failure(mutation)` (`Failed(err)` on mutation).
    MutationFailure(usize),
    /// Field index on the flattened tagged-enum record.
    EnumField(u16),
}

/// Resolve every non-`_` payload binding for `pattern` against `kind`.
pub(crate) fn resolve_arm_bindings(
    l: &Lowerer<'_>,
    kind: &MatchSubject,
    pattern: &MatchPattern,
    span: Span,
) -> Result<Vec<(String, Ty, ArmBindingSource)>, LowerError> {
    let MatchPattern::Variant {
        variant, bindings, ..
    } = pattern
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    match kind {
        MatchSubject::Resource { index, ok_ty, .. } => match variant.as_str() {
            "Ok" => {
                if let Some(b) = bindings.first().filter(|b| b.as_str() != "_") {
                    out.push((b.clone(), ok_ty.clone(), ArmBindingSource::Subject));
                }
            }
            "Failed" => {
                if let Some(b) = bindings.first().filter(|b| b.as_str() != "_") {
                    out.push((
                        b.clone(),
                        Ty::Record("Failure".into()),
                        ArmBindingSource::ResourceFailure(*index),
                    ));
                }
            }
            _ => {}
        },
        MatchSubject::Mutation { index, ok_ty } => match variant.as_str() {
            "Ok" => {
                if let Some(b) = bindings.first().filter(|b| b.as_str() != "_") {
                    out.push((
                        b.clone(),
                        ok_ty.clone(),
                        ArmBindingSource::MutationOk(*index),
                    ));
                }
            }
            "Failed" => {
                if let Some(b) = bindings.first().filter(|b| b.as_str() != "_") {
                    out.push((
                        b.clone(),
                        Ty::Record("Failure".into()),
                        ArmBindingSource::MutationFailure(*index),
                    ));
                }
            }
            _ => {}
        },
        MatchSubject::TaggedEnum { name } => {
            let Some(variants) = l.types.shapes.tagged_enums.get(name) else {
                return Ok(Vec::new());
            };
            let offset = l
                .types
                .shapes
                .enum_variant_offset(name, variant)
                .unwrap_or(1);
            let fields = variants
                .iter()
                .find(|(v, _)| v == variant)
                .map(|(_, f)| f.as_slice())
                .unwrap_or_default();
            for (k, (bname, (_, fty))) in bindings.iter().zip(fields).enumerate() {
                if bname == "_" {
                    continue;
                }
                let field_idx = crate::expr::field_operand(offset + k, bname, span)?;
                out.push((
                    bname.clone(),
                    fty.clone(),
                    ArmBindingSource::EnumField(field_idx),
                ));
            }
        }
        MatchSubject::StringEnum => {}
    }
    Ok(out)
}

/// Emit bytecode leaving one arm binding's value on the stack.
pub(crate) fn emit_arm_binding_value(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    source: &ArmBindingSource,
    ty: &Ty,
    scope: &Scope,
    locals: &mut u16,
    load_subject: &mut dyn FnMut(
        &mut Lowerer<'_>,
        &mut Asm,
        &Scope,
        &mut u16,
    ) -> Result<(), LowerError>,
) -> Result<(), LowerError> {
    match source {
        ArmBindingSource::Subject => {
            load_subject(l, asm, scope, locals)?;
        }
        ArmBindingSource::MutationOk(idx) => {
            asm.load_slot(l.mutation_slots[*idx]);
            emit_guarded_unwrap(l, asm, ty)?;
        }
        ArmBindingSource::ResourceFailure(idx) => {
            asm.failure_resource(l.resources[*idx]);
            emit_guarded_unwrap(l, asm, ty)?;
        }
        ArmBindingSource::MutationFailure(idx) => {
            asm.failure_mutation(l.mutations[*idx]);
            emit_guarded_unwrap(l, asm, ty)?;
        }
        ArmBindingSource::EnumField(field_idx) => {
            load_subject(l, asm, scope, locals)?;
            asm.field(*field_idx);
        }
    }
    Ok(())
}

impl Lowerer<'_> {
    /// Emit a synthetic unsettled derive owned by `owner` and register it in `self.derives`.
    pub(crate) fn push_unsettled_derive(
        &mut self,
        name: String,
        ty: &Ty,
        body: Code,
        owner: Option<ArmsId>,
        span: Span,
    ) -> Result<(u32, DerivesId), LowerError> {
        let type_id = self.ty_id(ty)?;
        let row = self.b.derive(&name, type_id, body);
        self.b.set_derive_unsettled(row, owner);
        let idx = self.derives.len() as u32;
        self.derives.push(row);
        if let Some(sites) = &mut self.sites {
            sites.derives.push(crate::sites::Declared {
                name,
                span,
                instance: self.sharing.instance,
                component: None,
            });
        }
        Ok((idx, row))
    }

    /// Lower `Node::MatchArms` into a deterministic right-nested binary `RegionKind::When` tree
    /// preserving `Owner::Arm { tag, arm: i as u8 }` for stateful child components (`LLP 1223.001` D6).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_match_arms(
        &mut self,
        tag: u32,
        subject: &Expr,
        outcome: Option<&OutcomeSubject>,
        arms: &[ViewMatchArm],
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        if arms.is_empty() {
            return Ok(());
        }
        let kind = classify_subject(self, subject, outcome, scope, span)?;
        // Evaluate non-ident non-outcome subjects once via a shared derive (`P1`).
        let shared_subj: Option<DerivesId> = if outcome.is_none()
            && !matches!(subject, Expr::Ident(..))
        {
            let (code, ty) = self.typed_code(subject, scope, locals)?;
            let (_, row) =
                self.push_unsettled_derive("__match_subj".into(), &ty, code, arm, subject.span())?;
            Some(row)
        } else {
            None
        };

        if arms.len() == 1 {
            // Single-arm match (e.g. 1-variant enum or single `_`): wrap in one `When(true)`
            // so `Owner::Arm { tag, arm: 0 }` still owns a real `ArmsId`.
            let cond = self.b.constant(&Value::Bool(true));
            let plan_arms = self.match_region(tag, span, parent, arm, order, cond);
            return self.lower_match_arm_body(
                tag,
                0,
                &arms[0],
                &kind,
                subject,
                shared_subj,
                plan_arms[0],
                scope,
                locals,
                parent_tag,
            );
        }

        self.lower_match_arm_chain(
            tag,
            span,
            0,
            arms,
            &kind,
            subject,
            shared_subj,
            parent,
            arm,
            order,
            scope,
            locals,
            parent_tag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_match_arm_chain(
        &mut self,
        tag: u32,
        span: Span,
        idx: usize,
        arms: &[ViewMatchArm],
        kind: &MatchSubject,
        subject: &Expr,
        shared_subj: Option<DerivesId>,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        let current = &arms[idx];
        let mut asm = Asm::new();
        let mut lcl = locals;
        emit_pattern_cond(
            self,
            &mut asm,
            kind,
            &current.pattern,
            scope,
            &mut lcl,
            &mut |l, asm, sc, lc| {
                if let Some(row) = shared_subj {
                    asm.load_derive(row);
                    Ok(())
                } else {
                    expr::compile(l, asm, subject, sc, lc).map(|_| ())
                }
            },
        )?;
        let cond_code = self.b.code(asm);
        let plan_arms = self.match_region(tag, span, parent, arm, order, cond_code);

        self.lower_match_arm_body(
            tag,
            idx,
            current,
            kind,
            subject,
            shared_subj,
            plan_arms[0],
            scope,
            locals,
            parent_tag,
        )?;

        if idx + 2 == arms.len() {
            // Exhaustive final arm lowers directly in `plan_arms[1]`.
            self.lower_match_arm_body(
                tag,
                idx + 1,
                &arms[idx + 1],
                kind,
                subject,
                shared_subj,
                plan_arms[1],
                scope,
                locals,
                parent_tag,
            )
        } else {
            let mut else_scope = scope.clone();
            else_scope.push_none();
            self.lower_match_arm_chain(
                tag,
                span,
                idx + 1,
                arms,
                kind,
                subject,
                shared_subj,
                None,
                Some(plan_arms[1]),
                0,
                &else_scope,
                locals,
                parent_tag,
            )
        }
    }

    /// One `When` region of a view `match` and its site. A match of N arms
    /// is N - 1 such regions, each declared by the `match` (`Sites::regions`).
    fn match_region(
        &mut self,
        tag: u32,
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        cond: Code,
    ) -> Vec<ArmsId> {
        let unit = self.b.constant(&Value::Unit);
        let (_r, plan_arms) = self
            .b
            .region(RegionKind::When, parent, arm, order, cond, unit, 2);
        if let Some(sites) = &mut self.sites {
            sites.region(tag, span, self.components.active_instance);
        }
        plan_arms
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_match_arm_body(
        &mut self,
        tag: u32,
        arm_index: usize,
        view_arm: &ViewMatchArm,
        kind: &MatchSubject,
        subject: &Expr,
        shared_subj: Option<DerivesId>,
        arm_id: ArmsId,
        outer_scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        let mut inner = outer_scope.clone();
        inner.push_none();
        let bindings = resolve_arm_bindings(self, kind, &view_arm.pattern, view_arm.span)?;
        if !bindings.is_empty() {
            let mut entries = Vec::with_capacity(bindings.len());
            for (bname, bty, source) in bindings {
                let mut asm = Asm::new();
                let mut lcl = locals;
                emit_arm_binding_value(
                    self,
                    &mut asm,
                    &source,
                    &bty,
                    &inner,
                    &mut lcl,
                    &mut |l, asm, sc, lc| {
                        if let Some(row) = shared_subj {
                            asm.load_derive(row);
                            Ok(())
                        } else {
                            expr::compile(l, asm, subject, sc, lc).map(|_| ())
                        }
                    },
                )?;
                let code = self.b.code(asm);
                let (d_idx, _) = self.push_unsettled_derive(
                    format!("__arm_{bname}"),
                    &bty,
                    code,
                    Some(arm_id),
                    view_arm.span,
                )?;
                entries.push((bname, Ref::Derive(d_idx), bty));
            }
            inner.push(entries);
        }
        self.arm_scopes
            .insert((tag, arm_index as u8), (arm_id, inner.clone()));
        self.nodes(
            &view_arm.body,
            None,
            Some(arm_id),
            &inner,
            locals,
            parent_tag,
        )
    }

    /// Lower view-local `Node::Let`, threading sibling `next_order` without introducing any wrapper node
    /// (`LLP 1223.001` D5). Routes reads uniformly through unsettled derives (`Opcode::LoadDerive`)
    /// so every text, attribute, and event handler (all 89 handlers) shares one evaluation (`P1`).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_let_node(
        &mut self,
        name: &str,
        value: &Expr,
        body: &[Node],
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        next_order: &mut usize,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        let uses = count_ident_reads_in_nodes(body, name);
        let mut inner = scope.clone();
        if uses == 0 {
            // Still compile once to preserve any lowering-time expression validation,
            // without adding a dead derive row to the plan (`P9`).
            let _ = self.typed_code(value, scope, locals)?;
        } else {
            let (code, ty) = self.typed_code(value, scope, locals)?;
            let (d_idx, _) =
                self.push_unsettled_derive(format!("__let_{name}"), &ty, code, arm, span)?;
            inner.push(vec![(name.to_owned(), Ref::Derive(d_idx), ty)]);
        }
        self.nodes_ordered(body, parent, arm, next_order, &inner, locals, parent_tag)
    }

    /// Lower `Node::WithStyle`, pushing inherited defaults onto `self.inherited_styles` and threading
    /// sibling `next_order` (`LLP 1223.001` D2).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lower_with_style_node(
        &mut self,
        attrs: &[Attr],
        body: &[Node],
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        next_order: &mut usize,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        self.inherited_styles.push(attrs.to_vec());
        let res = self.nodes_ordered(body, parent, arm, next_order, scope, locals, parent_tag);
        self.inherited_styles.pop();
        res
    }

    /// Collect applicable defaults from active `with style(...)` frames for `tag` under `parent_tag`,
    /// never overriding attributes already present on the element (`LLP 1223.001` D2).
    pub(crate) fn with_style_defaults(
        &self,
        tag: &str,
        parent_tag: Option<&str>,
        existing: &[Attr],
    ) -> Vec<Attr> {
        if self.inherited_styles.is_empty() {
            return Vec::new();
        }
        let inline_text_run = INLINE_TEXT_RUN_TAGS.contains(&tag)
            && parent_tag.is_some_and(|p| PARAGRAPH_PARENTS.contains(&p));
        let is_text_or_control = TEXT_AND_CONTROL_TAGS.contains(&tag);
        let mut chosen: Vec<Attr> = Vec::new();
        // Iterate innermost-to-outermost so inner `with style(...)` overrides outer frames.
        for frame in self.inherited_styles.iter().rev() {
            for attr in frame.iter().rev() {
                if existing.iter().any(|a| a.name == attr.name)
                    || chosen.iter().any(|a| a.name == attr.name)
                {
                    continue;
                }
                let applicable = if CONTAINER_INHERITED.contains(&attr.name.as_str()) {
                    !(attr.name == "color-scheme" && inline_text_run)
                } else if attr.name == "color" && tag == "svg" {
                    // Inline `<svg>` draws `stroke="currentColor"` / `fill="currentColor"` from
                    // its own `color` style (`LLP 1223.001` D2).
                    true
                } else if TEXT_CONTROL_INHERITED.contains(&attr.name.as_str()) {
                    is_text_or_control
                } else {
                    false
                };
                if applicable {
                    let mut inherited = attr.clone();
                    inherited.written = false;
                    chosen.push(inherited);
                }
            }
        }
        chosen
    }
}

/// Count unshadowed reads of `name` inside `nodes` (for dead-`let` elision).
fn count_ident_reads_in_nodes(nodes: &[Node], name: &str) -> usize {
    let mut total = 0usize;
    for node in nodes {
        for e in node.exprs() {
            total += count_ident_reads_in_expr(e, name);
        }
        for (children, binds) in node.scoped_child_lists() {
            if !binds.contains(name) {
                total += count_ident_reads_in_nodes(children, name);
            }
        }
    }
    total
}

fn count_ident_reads_in_expr(e: &Expr, name: &str) -> usize {
    let mut count = usize::from(matches!(e, Expr::Ident(n, _) if n == name));
    for (child, binds) in e.scoped_operands() {
        if !binds.contains(name) {
            count += count_ident_reads_in_expr(child, name);
        }
    }
    count
}
