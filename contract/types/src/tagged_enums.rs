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
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Node<'a> {
        Shape(&'a str),
        Enum(&'a str),
    }
    let mut edges: BTreeMap<Node<'_>, Vec<(Node<'_>, &str, Span)>> = BTreeMap::new();
    fn leaf_node<'a>(ty: &'a TypeExpr, shapes: &Shapes) -> Option<Node<'a>> {
        let mut cur = ty;
        while let TypeExpr::Option(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::BoundedList(inner, _, _) = cur
        {
            cur = inner;
        }
        let TypeExpr::Named(name, _) = cur else {
            return None;
        };
        if shapes.tagged_enums.contains_key(name) {
            Some(Node::Enum(name.as_str()))
        } else if shapes.map.contains_key(name) {
            Some(Node::Shape(name.as_str()))
        } else {
            None
        }
    }
    for s in &file.shapes {
        let entry = edges.entry(Node::Shape(&s.name)).or_default();
        for f in &s.fields {
            if let Some(target) = leaf_node(&f.ty, shapes) {
                entry.push((target, f.name.as_str(), f.span));
            }
        }
    }
    for e in &file.enums {
        let entry = edges.entry(Node::Enum(&e.name)).or_default();
        for v in &e.variants {
            for f in &v.fields {
                if let Some(target) = leaf_node(&f.ty, shapes) {
                    entry.push((target, f.name.as_str(), f.span));
                }
            }
        }
    }
    let mut state: BTreeMap<Node<'_>, u8> = BTreeMap::new();
    let nodes: Vec<Node<'_>> = file.enums.iter().map(|e| Node::Enum(&e.name)).collect();
    for root in nodes {
        if state.get(&root).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut path: Vec<(Node<'_>, usize)> = vec![(root, 0)];
        state.insert(root, 1);
        while let Some(top) = path.last_mut() {
            let (node, cursor) = *top;
            top.1 += 1;
            let list = edges.get(&node).map(Vec::as_slice).unwrap_or_default();
            let Some(&(next, fname, fspan)) = list.get(cursor) else {
                state.insert(node, 2);
                path.pop();
                continue;
            };
            match state.get(&next).copied().unwrap_or(0) {
                0 => {
                    state.insert(next, 1);
                    path.push((next, 0));
                }
                1 => {
                    fn node_name<'a>(n: Node<'a>) -> &'a str {
                        match n {
                            Node::Shape(s) | Node::Enum(s) => s,
                        }
                    }
                    let start = path.iter().position(|&(n, _)| n == next).unwrap_or(0);
                    let mut cycle: Vec<&str> =
                        path[start..].iter().map(|&(n, _)| node_name(n)).collect();
                    cycle.push(node_name(next));
                    return err(
                        "type-enum-recursive",
                        format!(
                            "field `{fname}` makes a recursive type cycle ({}); plan values are finite trees",
                            cycle.join(" -> ")
                        ),
                        fspan,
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
