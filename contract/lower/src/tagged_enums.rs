//! Lowering for opaque `Id<T[, carrier]>` cross-carrier boundaries and
//! payload-bearing tagged `enum` constructors and exhaustive `match`
//! expressions (LLP 1196 D2).
//!
//! Each `enum Name` lowers to a single `TypeKind::Record` with field 0 `"$"`
//! holding the variant discriminant tag followed by each variant's payload
//! fields (`Variant__field`), with inactive fields initialized to deterministic
//! typed zero values.

use crate::expr::{compile, LocalScope};
use crate::{err, LowerError, Lowerer};
use contract_syntax::{EnumMatchArm, Expr, IdCarrier, Span};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::{Opcode, Stdlib, TypesId};

/// Insert canonical number-to-string printing only where a number-carried
/// `Id<T, number>` meets a string-carried `Id<T, string>` site.
pub(crate) fn coerce_id(asm: &mut Asm, have: &Ty, want: &Ty) {
    if let (Ty::Id(a, IdCarrier::Number), Ty::Id(b, IdCarrier::String)) = (have, want) {
        if a == b {
            asm.call(Stdlib::ToString);
        }
    }
}

/// Emit `formatId(id)` -> `string` (canonical `ToString` for number carrier,
/// zero instructions for string carrier).
pub(crate) fn compile_format_id(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Result<Ty, LowerError> {
    let [arg] = args else {
        return err("lower-format-id", "`formatId` takes one `Id<T>`", span);
    };
    let have = compile(l, asm, arg, scope, locals)?;
    if matches!(have, Ty::Id(_, IdCarrier::Number | IdCarrier::Int)) {
        asm.call(Stdlib::ToString);
    }
    Ok(Ty::String)
}

/// Register or fetch the plan `TypesId` for a declared payload `enum`.
pub(crate) fn enum_ty_id(l: &mut Lowerer<'_>, name: &str) -> Result<TypesId, LowerError> {
    if let Some(id) = l.ty_ids.get(name) {
        return Ok(*id);
    }
    let fields = l.types.shapes.enum_record_fields(name).unwrap_or_default();
    let mut resolved = Vec::with_capacity(fields.len());
    for (fname, fty) in &fields {
        resolved.push((fname.clone(), l.ty_id(fty)?));
    }
    let refs: Vec<(&str, TypesId)> = resolved.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    let id = l.b.record(name, &refs);
    l.ty_ids.insert(name.to_owned(), id);
    Ok(id)
}

/// Push the deterministic typed zero value for an inactive variant payload field.
pub(crate) fn emit_zero(l: &mut Lowerer<'_>, asm: &mut Asm, ty: &Ty) -> Result<(), LowerError> {
    match ty {
        Ty::Number | Ty::Id(_, IdCarrier::Number) => {
            asm.number(0.0);
        }
        Ty::Int | Ty::Id(_, IdCarrier::Int) => {
            asm.int(0);
        }
        Ty::Float => {
            asm.number(0.0);
        }
        Ty::String | Ty::Id(_, IdCarrier::String) => {
            let id = l.b.str("");
            asm.str(id);
        }
        Ty::Enum(values) => {
            let first = values.first().map(String::as_str).unwrap_or("");
            let id = l.b.str(first);
            asm.str(id);
        }
        Ty::Bool => {
            asm.bool(false);
        }
        Ty::Unit => {
            asm.simple(Opcode::Unit);
        }
        Ty::Option(_) => {
            asm.simple(Opcode::None);
        }
        Ty::List(_) | Ty::BoundedList(_, _) => {
            asm.list(0);
        }
        Ty::Record(name) => {
            let fields = l.types.shapes.map.get(name).cloned().unwrap_or_default();
            for (_, fty) in &fields {
                emit_zero(l, asm, fty)?;
            }
            let id = l.ty_id(ty)?;
            asm.record(id);
        }
        Ty::TaggedEnum(name) => {
            let fields = l.types.shapes.enum_record_fields(name).unwrap_or_default();
            for (_, fty) in &fields {
                emit_zero(l, asm, fty)?;
            }
            let id = enum_ty_id(l, name)?;
            asm.record(id);
        }
        Ty::Action(_) | Ty::Unknown => {
            asm.simple(Opcode::Unit);
        }
    }
    Ok(())
}

/// Lower `Enum.Variant` or `Enum.Variant(args…)` into a tagged `Record`.
pub(crate) fn compile_variant(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    enum_name: &str,
    variant: &str,
    args: &[Expr],
    span: Span,
    LocalScope { scope, locals }: LocalScope<'_>,
) -> Result<Ty, LowerError> {
    let Some(variants) = l.types.shapes.tagged_enums.get(enum_name).cloned() else {
        return err(
            "lower-unknown-enum",
            format!("unknown enum `{enum_name}`"),
            span,
        );
    };
    let tag_id = l.b.str(variant);
    asm.str(tag_id);
    for (vname, fields) in &variants {
        if vname == variant {
            for (arg, (_, want_ty)) in args.iter().zip(fields) {
                let have = compile(l, asm, arg, scope, locals)?;
                coerce_id(asm, &have, want_ty);
            }
        } else {
            for (_, fty) in fields {
                emit_zero(l, asm, fty)?;
            }
        }
    }
    let ty_id = enum_ty_id(l, enum_name)?;
    asm.record(ty_id);
    Ok(Ty::TaggedEnum(enum_name.to_owned()))
}

/// Lower exhaustive `match subject { case ... => body, … }` over tagged `enum`,
/// string-vocab `enum`, or `Outcome` (`LLP 1196` D2b, `LLP 1223.001` D6).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_match(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    e: &Expr,
    subject: &Expr,
    outcome: Option<&contract_syntax::ast::vnext::OutcomeSubject>,
    arms: &[EnumMatchArm],
    span: Span,
    LocalScope { scope, locals }: LocalScope<'_>,
) -> Result<Ty, LowerError> {
    let kind = crate::match_view::classify_subject(l, subject, outcome, scope, span)?;
    let want_ty = contract_types::infer(e, scope, &l.types.shapes).ok();

    let subj_local = if outcome.is_none() {
        let _ = compile(l, asm, subject, scope, locals)?;
        asm.bind_local();
        Some(crate::next_local(locals, subject.span())?)
    } else {
        None
    };

    let end = asm.label();
    let mut out_ty = Ty::Unknown;
    for (idx, arm) in arms.iter().enumerate() {
        let is_last = idx + 1 == arms.len();
        let next = asm.label();
        if !is_last {
            crate::match_view::emit_pattern_cond(
                l,
                asm,
                &kind,
                &arm.pattern,
                scope,
                locals,
                &mut |_, asm, _, _| {
                    if let Some(slot) = subj_local {
                        asm.load_local(slot);
                    }
                    Ok(())
                },
            )?;
            asm.jump_if_false(next);
        }
        let bindings = crate::match_view::resolve_arm_bindings(l, &kind, &arm.pattern, arm.span)?;
        let mut inner = scope.clone();
        let mut bound_count = 0u16;
        let mut bound_entries = Vec::new();
        for (bname, bty, source) in bindings {
            crate::match_view::emit_arm_binding_value(
                l,
                asm,
                &source,
                &bty,
                scope,
                locals,
                &mut |_, asm, _, _| {
                    if let Some(slot) = subj_local {
                        asm.load_local(slot);
                    }
                    Ok(())
                },
            )?;
            asm.bind_local();
            let slot_idx = crate::next_local(locals, arm.span)?;
            bound_count += 1;
            bound_entries.push((bname, Ref::Local(u32::from(slot_idx)), bty));
        }
        if !bound_entries.is_empty() {
            inner.push(bound_entries);
        }
        let arm_ty = compile(l, asm, &arm.body, &inner, locals)?;
        if let Some(want) = &want_ty {
            coerce_id(asm, &arm_ty, want);
        }
        out_ty = out_ty.unify(&arm_ty).unwrap_or(arm_ty);
        for _ in 0..bound_count {
            *locals -= 1;
            asm.drop_local();
        }
        if !is_last {
            asm.jump(end);
            asm.place(next);
        }
    }
    asm.place(end);
    if subj_local.is_some() {
        *locals -= 1;
        asm.drop_local();
    }
    Ok(want_ty.unwrap_or(out_ty))
}
