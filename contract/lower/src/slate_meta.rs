//! Contract Slate v1 lowering helpers (`LLP 1229.005` D1/D2/D3/D4):
//! - Format-7 optional side tables (`persist_keys`, `load_settlements`, `mutation_policies`, `mount_hooks`);
//! - Slate expression intrinsics (`__i53`, `__f64`, `IntToFloat`, `{trunc,round,floor}ToInt`,
//!   `__res_phase`, `__res_current`, `__mut_phase`, `__mut_phase_keyed`);
//! - Nearest-ancestor `with style(...)` override pushing without wrapper nodes.

use crate::{err, expr, tagged_enums, LowerError, Lowerer};
use contract_syntax::{Attr, Expanded, Expr, Owner, Span};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::{ActionsId, Opcode, TypeKind, TypesId};

impl Lowerer<'_> {
    /// The plan type id for a checked type.
    pub(crate) fn ty_id(&mut self, t: &Ty) -> Result<TypesId, LowerError> {
        Ok(match t {
            Ty::Number => self.b.primitive(TypeKind::Number),
            Ty::Int => self.b.primitive(TypeKind::Int),
            Ty::Float => self.b.primitive(TypeKind::Float),
            Ty::String => self.b.primitive(TypeKind::String),
            Ty::Enum(values) => self.b.string_enum(values),
            Ty::Id(_, contract_syntax::IdCarrier::Number) => self.b.primitive(TypeKind::Number),
            Ty::Id(_, contract_syntax::IdCarrier::Int) => self.b.primitive(TypeKind::Int),
            Ty::Id(_, contract_syntax::IdCarrier::String) => self.b.primitive(TypeKind::String),
            Ty::TaggedEnum(name) => tagged_enums::enum_ty_id(self, name)?,
            Ty::Bool => self.b.primitive(TypeKind::Bool),
            Ty::Unit => self.b.primitive(TypeKind::Unit),
            Ty::Option(inner) => {
                let e = self.ty_id(inner)?;
                self.b.option(e)
            }
            Ty::List(inner) | Ty::BoundedList(inner, _) => {
                let e = self.ty_id(inner)?;
                self.b
                    .list_with_maximum(e, t.list_maximum().and_then(std::num::NonZeroU32::new))
            }
            Ty::Record(name) => {
                if let Some(id) = self.ty_ids.get(name) {
                    return Ok(*id);
                }
                let fields = self.types.shapes.map.get(name).cloned().unwrap_or_default();
                let mut resolved = Vec::new();
                for (fname, fty) in &fields {
                    resolved.push((fname.clone(), self.ty_id(fty)?));
                }
                let refs: Vec<(&str, TypesId)> =
                    resolved.iter().map(|(n, t)| (n.as_str(), *t)).collect();
                let id = self.b.record(name, &refs);
                self.ty_ids.insert(name.clone(), id);
                id
            }
            Ty::Action(_) | Ty::Unknown => {
                return err(
                    "lower-unlowerable-type",
                    format!("`{t}` has no plan type"),
                    Span::default(),
                )
            }
        })
    }

    /// Push an overriding inherited-style frame whenever an element inside a `with style(...)`
    /// scope explicitly authors one of the active inherited properties (`LLP 1229.005` D4.2).
    /// Returns `true` if a frame was pushed (and must be popped after lowering children).
    pub(crate) fn push_with_style_overrides(&mut self, attrs: &[Attr]) -> bool {
        if self.inherited_styles.is_empty() {
            return false;
        }
        let overrides: Vec<Attr> = attrs
            .iter()
            .filter(|a| {
                self.inherited_styles
                    .iter()
                    .any(|frame| frame.iter().any(|fa| fa.name == a.name))
            })
            .cloned()
            .collect();
        if overrides.is_empty() {
            return false;
        }
        self.inherited_styles.push(overrides);
        true
    }

    /// Emit Format-7 Slate v1 optional side tables (`persist_keys`, `load_settlements`,
    /// `mutation_policies`, `mount_hooks`) with `0` rows on legacy plans (`P9`).
    pub(crate) fn emit_slate_meta(
        &mut self,
        ex: &Expanded,
        scope: &Scope,
    ) -> Result<(), LowerError> {
        let root = &ex.root;
        // 1. `persist_keys`
        for p in &root.persist {
            let Some(key) = &p.key else { continue };
            if let Some(si) = root
                .states
                .iter()
                .zip(&ex.owners)
                .position(|(s, o)| s.name == p.name && *o == Owner::Root)
            {
                self.b.persist_key(self.slots[si], key);
            }
        }
        // 2. `load_settlements`
        for (i, r) in root.resources.iter().enumerate() {
            let Some(ss) = &r.slate_settlement else {
                continue;
            };
            let resolve_act = |name: &Option<String>| -> Option<ActionsId> {
                name.as_deref()
                    .and_then(|n| self.action_names.get(n).copied())
                    .map(|idx| self.actions[idx])
            };
            self.b.load_settlement(
                0,
                self.resources[i],
                ss.keep,
                resolve_act(&ss.on_ok),
                resolve_act(&ss.on_err),
                resolve_act(&ss.on_settled),
            );
        }
        // 3. `mutation_policies`
        for (i, m) in root.mutations.iter().enumerate() {
            let Some(sp) = &m.slate_policy else { continue };
            let key_code = if let Some(ke) = &sp.key_expr {
                let mut key_scope = scope.clone();
                let mut params = Vec::with_capacity(sp.key_params.len());
                for (pi, (pname, pty)) in sp.key_params.iter().enumerate() {
                    let resolved = self.types.shapes.resolve(pty).unwrap_or(Ty::Unknown);
                    params.push((pname.clone(), Ref::Param(pi as u32), resolved));
                }
                if !params.is_empty() {
                    key_scope.push(params);
                }
                Some(self.expr_code(ke, &key_scope, 0)?)
            } else {
                None
            };
            let on_ok = sp
                .on_ok
                .as_deref()
                .and_then(|n| self.action_names.get(n).copied())
                .map(|idx| self.actions[idx]);
            let on_err = sp
                .on_err
                .as_deref()
                .and_then(|n| self.action_names.get(n).copied())
                .map(|idx| self.actions[idx]);
            let on_settled = sp
                .on_settled
                .as_deref()
                .and_then(|n| self.action_names.get(n).copied())
                .map(|idx| self.actions[idx]);
            self.b.mutation_policy(
                0,
                self.mutations[i],
                sp.policy,
                sp.cap,
                key_code,
                on_ok,
                on_err,
                on_settled,
                sp.captures_sent,
            );
        }
        // 4. `mount_hooks`
        for (idx, (act_name, span)) in root.mount_hooks.iter().enumerate() {
            let Some(&ai) = self.action_names.get(act_name.as_str()) else {
                return err(
                    "lower-mount-hook",
                    format!("`on mount:` hook action `{act_name}` not found"),
                    *span,
                );
            };
            let owner = match ex
                .mount_hook_owners
                .get(idx)
                .copied()
                .unwrap_or(Owner::Root)
            {
                Owner::Root | Owner::Instance => None,
                Owner::Arm { tag, arm } => self.arm_scopes.get(&(tag, arm)).map(|(id, _)| *id),
            };
            self.b.mount_hook(0, owner, self.actions[ai]);
        }
        Ok(())
    }
}

fn unwrap_u8_lit(e: &Expr) -> Option<u8> {
    match e {
        Expr::Number(n, _) => Some(*n as u8),
        Expr::Call(name, args, _) if name == "__i53" => match args.first() {
            Some(Expr::Number(n, _)) => Some(*n as u8),
            _ => None,
        },
        _ => None,
    }
}

/// Compile Slate v1 expression intrinsics into checked Format-7 opcodes.
pub(crate) fn compile_intrinsic(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Option<Result<Ty, LowerError>> {
    match name {
        "__i53" => Some(match args.first() {
            Some(Expr::Number(n, _)) => {
                asm.int(*n as i64);
                Ok(Ty::Int)
            }
            _ => err("lower-i53", "`__i53` expects an integer literal", span),
        }),
        "__f64" => Some(match args.first() {
            Some(Expr::Number(n, _)) => {
                asm.number(if *n == 0.0 { 0.0 } else { *n });
                Ok(Ty::Float)
            }
            _ => err("lower-f64", "`__f64` expects a float literal", span),
        }),
        "IntToFloat" => Some((|| {
            let [arg] = args else {
                return err("lower-int-to-float", "`IntToFloat` takes 1 argument", span);
            };
            expr::compile(l, asm, arg, scope, locals)?;
            asm.simple(Opcode::IntToFloat);
            Ok(Ty::Float)
        })()),
        "truncToInt" | "roundToInt" | "floorToInt" => Some((|| {
            let [arg] = args else {
                return err(
                    "lower-float-to-int",
                    format!("`{name}` takes 1 argument"),
                    span,
                );
            };
            expr::compile(l, asm, arg, scope, locals)?;
            let mode = match name {
                "truncToInt" => 0,
                "roundToInt" => 1,
                _ => 2,
            };
            asm.float_to_int(mode);
            Ok(Ty::Int)
        })()),
        "__res_phase" => Some((|| {
            let [Expr::Ident(target, _), kind_e] = args else {
                return err(
                    "lower-res-phase",
                    "`__res_phase` expects `(resource, phase)`",
                    span,
                );
            };
            let Some(kind) = unwrap_u8_lit(kind_e) else {
                return err(
                    "lower-res-phase",
                    "`__res_phase` expects a literal phase",
                    span,
                );
            };
            let Some((Ref::Resource(i), _)) = scope.lookup(target) else {
                return err(
                    "lower-res-phase",
                    format!("`{target}` is not a resource"),
                    span,
                );
            };
            asm.resource_phase(l.resources[i as usize], kind);
            Ok(Ty::Bool)
        })()),
        "__res_current" => Some((|| {
            let [Expr::Ident(target, _)] = args else {
                return err(
                    "lower-res-current",
                    "`__res_current` expects `(resource)`",
                    span,
                );
            };
            let Some((Ref::Resource(i), ty)) = scope.lookup(target) else {
                return err(
                    "lower-res-current",
                    format!("`{target}` is not a resource"),
                    span,
                );
            };
            let ty = ty.clone();
            asm.load_resource_current(l.resources[i as usize]);
            Ok(Ty::Option(Box::new(ty)))
        })()),
        "__res_fallback" => Some((|| {
            let [Expr::Ident(target, _)] = args else {
                return err(
                    "lower-res-fallback",
                    "`__res_fallback` expects `(resource)`",
                    span,
                );
            };
            let Some((Ref::Resource(i), ty)) = scope.lookup(target) else {
                return err(
                    "lower-res-fallback",
                    format!("`{target}` is not a resource"),
                    span,
                );
            };
            let ty = ty.clone();
            let idx = i as usize;
            let val = if let Some(p) = l
                .root
                .resources
                .get(idx)
                .and_then(|r| r.placeholder.as_ref())
            {
                if p.source == contract_types::placeholder::EMPTY {
                    contract_types::placeholder::materialize(
                        &ty,
                        &p.args,
                        &l.types.shapes,
                        target,
                        p.span,
                    )
                    .map_err(|errs| LowerError {
                        id: errs[0].id,
                        message: errs[0].message.clone(),
                        span: errs[0].span,
                    })?
                } else {
                    contract_types::placeholder::zero(&ty, &l.types.shapes).ok_or_else(|| {
                        LowerError {
                            id: "lower-res-fallback",
                            message: format!("`{target}` has no fallback value"),
                            span,
                        }
                    })?
                }
            } else {
                contract_types::placeholder::zero(&ty, &l.types.shapes).ok_or_else(|| {
                    LowerError {
                        id: "lower-res-fallback",
                        message: format!("`{target}` has no fallback value"),
                        span,
                    }
                })?
            };
            emit_const_value(l, asm, &val, &ty)?;
            Ok(ty)
        })()),
        "__mut_phase" => Some((|| {
            let [Expr::Ident(target, _), kind_e] = args else {
                return err(
                    "lower-mut-phase",
                    "`__mut_phase` expects `(mutation, phase)`",
                    span,
                );
            };
            let Some(kind) = unwrap_u8_lit(kind_e) else {
                return err(
                    "lower-mut-phase",
                    "`__mut_phase` expects a literal phase",
                    span,
                );
            };
            let Some((Ref::Mutation(i), _)) = scope.lookup(target) else {
                return err(
                    "lower-mut-phase",
                    format!("`{target}` is not a mutation"),
                    span,
                );
            };
            asm.mutation_phase(l.mutations[i as usize], kind);
            Ok(Ty::Bool)
        })()),
        "__mut_phase_keyed" => Some((|| {
            let [Expr::Ident(target, _), kind_e, key] = args else {
                return err(
                    "lower-mut-phase-keyed",
                    "`__mut_phase_keyed` expects `(mutation, phase, key)`",
                    span,
                );
            };
            let Some(kind) = unwrap_u8_lit(kind_e) else {
                return err(
                    "lower-mut-phase-keyed",
                    "`__mut_phase_keyed` expects a literal phase",
                    span,
                );
            };
            let Some((Ref::Mutation(i), _)) = scope.lookup(target) else {
                return err(
                    "lower-mut-phase-keyed",
                    format!("`{target}` is not a mutation"),
                    span,
                );
            };
            expr::compile(l, asm, key, scope, locals)?;
            asm.mutation_phase_keyed(l.mutations[i as usize], kind);
            Ok(Ty::Bool)
        })()),
        _ => None,
    }
}

fn emit_const_value(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    v: &exact_plan::Value,
    ty: &Ty,
) -> Result<(), LowerError> {
    use exact_plan::Value;
    match v {
        Value::Number(n) => {
            asm.number(*n);
        }
        Value::Int(i) => {
            asm.int(*i);
        }
        Value::Float(f) => {
            asm.number(if *f == 0.0 { 0.0 } else { *f });
        }
        Value::Bool(b) => {
            asm.bool(*b);
        }
        Value::HeapStr(_) | Value::InlineStr(_) => {
            let id = l.b.str(v.as_str().unwrap_or_default());
            asm.str(id);
        }
        Value::Unit => {
            asm.simple(Opcode::Unit);
        }
        Value::Option(None) => {
            asm.simple(Opcode::None);
        }
        Value::Option(Some(inner)) => {
            let inner_ty = match ty {
                Ty::Option(t) => t.as_ref(),
                other => other,
            };
            emit_const_value(l, asm, inner, inner_ty)?;
            asm.simple(Opcode::Some);
        }
        Value::List(items) => {
            let elem_ty = match ty {
                Ty::List(t) | Ty::BoundedList(t, _) => t.as_ref(),
                other => other,
            };
            for item in items.iter() {
                emit_const_value(l, asm, item, elem_ty)?;
            }
            asm.list(items.len() as u32);
        }
        Value::Record(fields) => {
            let field_tys: Vec<Ty> = match ty {
                Ty::Record(name) => l
                    .types
                    .shapes
                    .map
                    .get(name)
                    .map(|fs| fs.iter().map(|(_, t)| t.clone()).collect())
                    .unwrap_or_default(),
                Ty::TaggedEnum(name) => l
                    .types
                    .shapes
                    .enum_record_fields(name)
                    .map(|fs| fs.into_iter().map(|(_, t)| t).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for (i, f) in fields.iter().enumerate() {
                let ft = field_tys.get(i).unwrap_or(&Ty::Unknown);
                emit_const_value(l, asm, f, ft)?;
            }
            let tid = l.ty_id(ty)?;
            asm.record(tid);
        }
    }
    Ok(())
}
