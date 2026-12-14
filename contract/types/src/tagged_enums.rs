//! Payload-bearing tagged `enum` declarations, variant constructors, and
//! exhaustive `match` typing (LLP 1196 D2b).

use crate::{checks, err, ids, infer, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, File, Span, TypeExpr};
use std::collections::BTreeMap;

/// Pre-register top-level `enum` names into `shapes` before shape cycle checks
/// so `type`/`shape` fields can resolve declared enum references.
pub(crate) fn register_names(file: &File, shapes: &mut Shapes) -> Result<(), TypeError> {
    for decl in &file.enums {
        if shapes.map.contains_key(&decl.name) || shapes.tagged_enums.contains_key(&decl.name) {
            return err(
                "type-duplicate-enum",
                format!("`{}` is already declared as a shape or enum", decl.name),
                decl.span,
            );
        }
        shapes.tagged_enums.insert(decl.name.clone(), Vec::new());
    }
    Ok(())
}

/// Check enum/shape cycles and populate variant field types into `shapes`.
pub(crate) fn declare(file: &File, shapes: &mut Shapes) -> Result<(), TypeError> {
    check_cycles(file, shapes)?;
    for decl in &file.enums {
        let mut variants = Vec::with_capacity(decl.variants.len());
        for variant in &decl.variants {
            let mut fields = Vec::with_capacity(variant.fields.len());
            for field in &variant.fields {
                let holder = format!("field `{}` of `{}.{}`", field.name, decl.name, variant.name);
                let ty = shapes.resolve_value(&field.ty, &holder)?;
                fields.push((field.name.clone(), ty));
            }
            variants.push((variant.name.clone(), fields));
        }
        shapes.tagged_enums.insert(decl.name.clone(), variants);
    }
    Ok(())
}

/// Reject recursive cycles through shapes and tagged enums.
fn check_cycles(file: &File, shapes: &Shapes) -> Result<(), TypeError> {
    // Shape-only cycles have already been checked by check_shape_cycles.
    if file.enums.is_empty() {
        return Ok(());
    }
    // Registration rejects duplicate names across both kinds of declaration.
    let mut fields = BTreeMap::new();
    for s in &file.shapes {
        fields.insert(s.name.as_str(), s.fields.iter().collect::<Vec<_>>());
    }
    for e in &file.enums {
        let payload = e.variants.iter().flat_map(|v| &v.fields).collect();
        fields.insert(e.name.as_str(), payload);
    }
    let mut state = BTreeMap::new();
    for root in file.enums.iter().map(|e| e.name.as_str()) {
        if state.contains_key(root) {
            continue;
        }
        let mut path = vec![(root, fields[root].iter())];
        state.insert(root, 1);
        while let Some((name, cursor)) = path.last_mut() {
            let Some(field) = cursor.next() else {
                state.insert(*name, 2);
                path.pop();
                continue;
            };
            let mut leaf = &field.ty;
            while let TypeExpr::Option(inner, _)
            | TypeExpr::List(inner, _)
            | TypeExpr::BoundedList(inner, _, _) = leaf
            {
                leaf = inner;
            }
            let next = match leaf {
                TypeExpr::Named(n, _) => n.as_str(),
                TypeExpr::Action(None, _) => "action",
                _ => continue,
            };
            // Primitive names may also be declared. Follow only actual record or enum references.
            if !fields.contains_key(next)
                || !matches!(
                    shapes.resolve_unbounded(leaf),
                    Ok(Ty::Record(_) | Ty::TaggedEnum(_))
                )
            {
                continue;
            }
            match state.get(next) {
                None => {
                    state.insert(next, 1);
                    path.push((next, fields[next].iter()));
                }
                Some(1) => {
                    let start = path.iter().position(|&(n, _)| n == next).unwrap();
                    let mut cycle: Vec<_> = path[start..].iter().map(|&(n, _)| n).collect();
                    cycle.push(next);
                    return err(
                        "type-enum-recursive",
                        format!(
                            "field `{}` makes a recursive type cycle ({}); plan values are finite trees",
                            field.name,
                            cycle.join(" -> ")
                        ),
                        field.span,
                    );
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Type-check `Enum.Variant` or `Enum.Variant(args…)`.
pub(crate) fn infer_variant(
    enum_name: &str,
    variant: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let Some(variants) = shapes.tagged_enums.get(enum_name) else {
        return err(
            "type-unknown-enum",
            format!("unknown enum `{enum_name}`"),
            span,
        );
    };
    let Some((_, fields)) = variants.iter().find(|(v, _)| v == variant) else {
        let choices = variants
            .iter()
            .map(|(v, _)| format!("`{v}`"))
            .collect::<Vec<_>>()
            .join(", ");
        return err(
            "type-unknown-variant",
            format!("`{enum_name}` has no variant `{variant}`; declared variants: {choices}"),
            span,
        );
    };
    if args.len() != fields.len() {
        let sig = fields
            .iter()
            .map(|(n, t)| format!("{n}: {t}"))
            .collect::<Vec<_>>()
            .join(", ");
        let form = if fields.is_empty() {
            format!("`{enum_name}.{variant}`")
        } else {
            format!("`{enum_name}.{variant}({sig})`")
        };
        return err(
            "type-arity",
            format!(
                "`{enum_name}.{variant}` takes {} argument(s), given {}; expected {form}",
                fields.len(),
                args.len()
            ),
            span,
        );
    }
    for (arg, (fname, want)) in args.iter().zip(fields) {
        let have = infer(arg, scope, shapes)?;
        if !checks::accepts_expr(want, arg, &have, scope, shapes) {
            let hint = ids::mismatch_hint(want, &have);
            return err(
                "type-argument",
                format!(
                    "field `{fname}` of `{enum_name}.{variant}` expects `{want}`, given `{have}`{hint}"
                ),
                arg.span(),
            );
        }
    }
    Ok(Ty::TaggedEnum(enum_name.to_owned()))
}

impl Shapes {
    /// Flattened tagged-record layout for a declared payload `enum`: field 0 is
    /// the variant tag `"$": enum<...>`, followed by each variant's payload
    /// fields in declaration order (`Variant__field`).
    pub fn enum_record_fields(&self, enum_name: &str) -> Option<Vec<(String, Ty)>> {
        let variants = self.tagged_enums.get(enum_name)?;
        let tags: Vec<String> = variants.iter().map(|(v, _)| v.clone()).collect();
        let mut out = Vec::new();
        out.push(("$".to_owned(), Ty::Enum(tags)));
        for (vname, fields) in variants {
            for (fname, fty) in fields {
                out.push((format!("{vname}__{fname}"), fty.clone()));
            }
        }
        Some(out)
    }

    /// Starting record field index for `variant`'s payload fields inside the
    /// flattened tagged record (after field 0 `"$"`).
    pub fn enum_variant_offset(&self, enum_name: &str, variant: &str) -> Option<usize> {
        let variants = self.tagged_enums.get(enum_name)?;
        let mut offset = 1usize;
        for (vname, fields) in variants {
            if vname == variant {
                return Some(offset);
            }
            offset += fields.len();
        }
        None
    }
}

#[test]
fn mixed_cycles_follow_resolved_field_types() {
    for (name, recursive) in [("string", false), ("action", true), ("Row", true)] {
        let src = format!(
            "enum Node = Done | More(value: option<{name}>[])\ntype {name} = {{ back: Node }}\n"
        );
        let file = contract_syntax::parse(&src).unwrap();
        let checked = crate::check_declarations(&file, None);
        if recursive {
            let err = checked.unwrap_err();
            assert_eq!(err.id, "type-enum-recursive");
            assert!(err.message.contains(&format!("Node -> {name} -> Node")));
        } else {
            checked.unwrap();
        }
    }
}
