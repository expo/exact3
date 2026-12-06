//! Lowering unified `operation` declarations (`LLP 1203.002`, `LLP 1216.000` D2/F4)
//! from Contract's shared expression AST into validated `exact_operation::form::Checked`
//! bytecode (`EXOP`). Linked only when a file declares `operation` (`P9`).

use crate::{err, LowerError};
use contract_syntax::{BinOp, Expr, File, OperationDecl, OperationStep, Span, TypeExpr, UnOp};
use exact_operation::form::{Builder, Checked, Compare, Fields, Instruction, Type};
use std::collections::BTreeMap;

/// A compiled and validated `LLP 1203.002` declared operation.
#[derive(Debug)]
pub struct CompiledOperation {
    /// Operation name.
    pub name: String,
    /// Refusal code strings indexed by the form's `code: u8`.
    pub codes: Vec<String>,
    /// Validated `EXOP` bytecode form ready for `exact_operation::evaluate`.
    pub form: Checked,
}

/// Compile every `operation` declared in `file` against its `collection` and `shape` schemas.
pub fn compile_operations(file: &File) -> Result<Vec<CompiledOperation>, Vec<LowerError>> {
    if file.operations.is_empty() {
        return Ok(Vec::new());
    }
    let collections = collection_schemas(file);
    let mut compiled = Vec::with_capacity(file.operations.len());
    let mut errors = Vec::new();
    for decl in &file.operations {
        match compile_one(decl, &collections) {
            Ok(op) => compiled.push(op),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(compiled)
    } else {
        Err(errors)
    }
}

struct CollectionSchema {
    id: u16,
    fields: BTreeMap<String, (u32, Type)>,
}

fn collection_schemas(file: &File) -> BTreeMap<String, CollectionSchema> {
    let mut shapes: BTreeMap<&str, BTreeMap<String, (u32, Type)>> = BTreeMap::new();
    for shape in &file.shapes {
        let mut fields = BTreeMap::new();
        for (idx, field) in shape.fields.iter().enumerate() {
            if let Some(ty) = map_op_type(&field.ty) {
                fields.insert(field.name.clone(), (idx as u32, ty));
            }
        }
        shapes.insert(&shape.name, fields);
    }
    let mut out = BTreeMap::new();
    for (ci, decl) in file.collections().iter().enumerate() {
        let fields = shapes.get(decl.shape.as_str()).cloned().unwrap_or_default();
        out.insert(
            decl.name.clone(),
            CollectionSchema {
                id: ci as u16,
                fields,
            },
        );
    }
    // Also permit standalone shape-backed collections by lowercased shape name in tests
    // where `collection` is omitted only when no collections table exists.
    if out.is_empty() {
        for (si, shape) in file.shapes.iter().enumerate() {
            let fields = shapes.get(shape.name.as_str()).cloned().unwrap_or_default();
            out.insert(
                shape.name.to_ascii_lowercase(),
                CollectionSchema {
                    id: si as u16,
                    fields,
                },
            );
        }
    }
    out
}

fn map_op_type(ty: &TypeExpr) -> Option<Type> {
    match ty {
        TypeExpr::Named(name, _) => match name.as_str() {
            "string" => Some(Type::Text),
            "number" => Some(Type::Int),
            "bool" => Some(Type::Bool),
            _ => None,
        },
        _ => None,
    }
}

fn compile_one(
    decl: &OperationDecl,
    collections: &BTreeMap<String, CollectionSchema>,
) -> Result<CompiledOperation, LowerError> {
    let mut param_types = Vec::with_capacity(decl.params.len());
    let mut param_map: BTreeMap<&str, (u8, Type)> = BTreeMap::new();
    for (i, p) in decl.params.iter().enumerate() {
        let Some(ast_ty) = &p.ty else {
            return err(
                "lower-operation-type",
                format!(
                    "operation `{}` parameter `{}` needs a type",
                    decl.name, p.name
                ),
                p.span,
            );
        };
        let Some(ty) = map_op_type(ast_ty) else {
            return err(
                "lower-operation-type",
                format!(
                    "operation `{}` parameter `{}` must be `string`, `number`, or `bool`",
                    decl.name, p.name
                ),
                p.span,
            );
        };
        param_types.push(ty);
        param_map.insert(&p.name, (i as u8, ty));
    }

    // Collect distinct refusal codes in source order.
    let mut codes: Vec<String> = Vec::new();
    let mut intern_code = |code: &str| -> u8 {
        if let Some(pos) = codes.iter().position(|c| c == code) {
            pos as u8
        } else {
            let idx = codes.len() as u8;
            codes.push(code.to_string());
            idx
        }
    };
    for step in &decl.steps {
        match step {
            OperationStep::Require { code, .. } => {
                intern_code(code);
            }
            OperationStep::Get { absent, .. } => {
                intern_code(absent);
            }
            OperationStep::Set { .. } => {}
        }
    }

    let mut builder = Builder::new(&param_types, codes.len() as u8);
    let mut slots: BTreeMap<String, (u8, String)> = BTreeMap::new();
    let mut next_slot = 0u8;

    let mut i = 0usize;
    while i < decl.steps.len() {
        match &decl.steps[i] {
            OperationStep::Require { cond, code, span } => {
                let ty = emit_expr(cond, &param_map, &slots, collections, &mut builder)?;
                if ty != Type::Bool {
                    return err(
                        "lower-operation-type",
                        "`require` condition must be `bool`",
                        *span,
                    );
                }
                let code_id = codes.iter().position(|c| c == code).unwrap() as u8;
                builder
                    .push(Instruction::Require { code: code_id })
                    .map_err(|r| map_refusal(r, *span))?;
                i += 1;
            }
            OperationStep::Get {
                slot,
                collection,
                keys,
                absent,
                span,
            } => {
                let Some(schema) = collections.get(collection) else {
                    return err(
                        "lower-operation-collection",
                        format!(
                            "unknown collection `{collection}` in operation `{}`",
                            decl.name
                        ),
                        *span,
                    );
                };
                if keys.is_empty() || keys.len() > 4 {
                    return err(
                        "lower-operation-key",
                        "collection `.get(...)` takes 1 to 4 key terms",
                        *span,
                    );
                }
                for key_expr in keys {
                    emit_expr(key_expr, &param_map, &slots, collections, &mut builder)?;
                }
                let slot_id = next_slot;
                next_slot += 1;
                let absent_id = codes.iter().position(|c| c == absent).unwrap() as u8;
                builder
                    .push(Instruction::Key {
                        collection: schema.id,
                        arity: keys.len() as u8,
                        slot: slot_id,
                        absent: absent_id,
                    })
                    .map_err(|r| map_refusal(r, *span))?;
                slots.insert(slot.clone(), (slot_id, collection.clone()));
                i += 1;
            }
            OperationStep::Set { slot, fields, span } => {
                // Coalesce consecutive `set` lines targeting the same slot so field numbers
                // emit in strictly ascending order as required by LLP 1203.002.
                let mut grouped: Vec<(String, &Expr, Span)> =
                    fields.iter().map(|(f, e, s)| (f.clone(), e, *s)).collect();
                let mut j = i + 1;
                while let Some(OperationStep::Set {
                    slot: next_s,
                    fields: next_f,
                    ..
                }) = decl.steps.get(j)
                {
                    if next_s != slot {
                        break;
                    }
                    grouped.extend(next_f.iter().map(|(f, e, s)| (f.clone(), e, *s)));
                    j += 1;
                }
                let Some((slot_id, coll_name)) = slots.get(slot) else {
                    return err(
                        "lower-operation-slot",
                        format!("unknown bound row `{slot}` in `set`"),
                        *span,
                    );
                };
                let schema = &collections[coll_name];
                let mut resolved: Vec<(u32, Type, &Expr, Span)> = Vec::with_capacity(grouped.len());
                for (fname, expr, fspan) in grouped {
                    let Some(&(fid, fty)) = schema.fields.get(&fname) else {
                        return err(
                            "lower-operation-field",
                            format!("collection `{coll_name}` has no field `{fname}`"),
                            fspan,
                        );
                    };
                    resolved.push((fid, fty, expr, fspan));
                }
                resolved.sort_by_key(|(fid, ..)| *fid);
                let mut field_words = Vec::with_capacity(resolved.len());
                for (fid, fty, expr, fspan) in resolved {
                    let have = emit_expr(expr, &param_map, &slots, collections, &mut builder)?;
                    if have != fty {
                        return err(
                            "lower-operation-type",
                            format!("field expects `{fty:?}`, given `{have:?}`"),
                            fspan,
                        );
                    }
                    field_words.push(fid);
                }
                builder
                    .push(Instruction::Set {
                        collection: schema.id,
                        slot: *slot_id,
                        fields: Fields::new(&field_words),
                    })
                    .map_err(|r| map_refusal(r, *span))?;
                i = j;
            }
        }
    }

    let bytes = builder.finish().map_err(|r| map_refusal(r, decl.span))?;
    let form = Checked::new(bytes).map_err(|r| map_refusal(r, decl.span))?;
    Ok(CompiledOperation {
        name: decl.name.clone(),
        codes,
        form,
    })
}

fn emit_expr(
    expr: &Expr,
    params: &BTreeMap<&str, (u8, Type)>,
    slots: &BTreeMap<String, (u8, String)>,
    collections: &BTreeMap<String, CollectionSchema>,
    builder: &mut Builder,
) -> Result<Type, LowerError> {
    match expr {
        Expr::Str(s, span) => {
            builder
                .push(Instruction::Text(s))
                .map_err(|r| map_refusal(r, *span))?;
            Ok(Type::Text)
        }
        Expr::Number(n, span) if n.fract() == 0.0 && n.is_finite() => {
            builder
                .push(Instruction::Int(*n as i64))
                .map_err(|r| map_refusal(r, *span))?;
            Ok(Type::Int)
        }
        Expr::Bool(b, span) => {
            builder
                .push(Instruction::Bool(*b))
                .map_err(|r| map_refusal(r, *span))?;
            Ok(Type::Bool)
        }
        Expr::Ident(name, span) => {
            let Some(&(idx, ty)) = params.get(name.as_str()) else {
                return err(
                    "lower-operation-name",
                    format!("unknown operation parameter `{name}`"),
                    *span,
                );
            };
            builder
                .push(Instruction::Param(idx))
                .map_err(|r| map_refusal(r, *span))?;
            Ok(ty)
        }
        Expr::Member(obj, field, span) if field == "bytes" => {
            let ty = emit_expr(obj, params, slots, collections, builder)?;
            if ty != Type::Text {
                return err(
                    "lower-operation-type",
                    "`.bytes` requires a `string` operand",
                    *span,
                );
            }
            builder
                .push(Instruction::Bytes)
                .map_err(|r| map_refusal(r, *span))?;
            Ok(Type::Int)
        }
        Expr::Member(obj, field, span) => {
            let Expr::Ident(slot_name, _) = obj.as_ref() else {
                return err(
                    "lower-operation-field",
                    "field access in an `operation` reads a bound row (`row.field`)",
                    *span,
                );
            };
            let Some((slot_id, coll_name)) = slots.get(slot_name) else {
                return err(
                    "lower-operation-slot",
                    format!("unknown bound row `{slot_name}`"),
                    *span,
                );
            };
            let Some(&(fid, fty)) = collections[coll_name].fields.get(field) else {
                return err(
                    "lower-operation-field",
                    format!("collection `{coll_name}` has no field `{field}`"),
                    *span,
                );
            };
            builder
                .push(Instruction::Field {
                    slot: *slot_id,
                    field: fid,
                    ty: fty,
                })
                .map_err(|r| map_refusal(r, *span))?;
            Ok(fty)
        }
        Expr::Unary(UnOp::Not, inner, span) => {
            let ty = emit_expr(inner, params, slots, collections, builder)?;
            if ty != Type::Bool {
                return err("lower-operation-type", "`!` requires `bool`", *span);
            }
            builder
                .push(Instruction::Not)
                .map_err(|r| map_refusal(r, *span))?;
            Ok(Type::Bool)
        }
        Expr::Unary(UnOp::Neg, inner, span) => {
            if let Expr::Number(n, _) = inner.as_ref() {
                if n.fract() == 0.0 && n.is_finite() {
                    builder
                        .push(Instruction::Int(-(*n as i64)))
                        .map_err(|r| map_refusal(r, *span))?;
                    return Ok(Type::Int);
                }
            }
            err(
                "lower-operation-expr",
                "negation in an `operation` applies only to integer literals",
                *span,
            )
        }
        Expr::Binary(op, left, right, span) => {
            let lt = emit_expr(left, params, slots, collections, builder)?;
            let rt = emit_expr(right, params, slots, collections, builder)?;
            match op {
                BinOp::And => {
                    if lt != Type::Bool || rt != Type::Bool {
                        return err("lower-operation-type", "`&&` requires `bool`", *span);
                    }
                    builder
                        .push(Instruction::And)
                        .map_err(|r| map_refusal(r, *span))?;
                }
                BinOp::Or => {
                    if lt != Type::Bool || rt != Type::Bool {
                        return err("lower-operation-type", "`||` requires `bool`", *span);
                    }
                    builder
                        .push(Instruction::Or)
                        .map_err(|r| map_refusal(r, *span))?;
                }
                BinOp::Eq | BinOp::Ne => {
                    if lt != rt {
                        return err(
                            "lower-operation-type",
                            format!("cannot compare `{lt:?}` with `{rt:?}`"),
                            *span,
                        );
                    }
                    let cmp = if *op == BinOp::Eq {
                        Compare::Eq
                    } else {
                        Compare::Ne
                    };
                    builder
                        .push(Instruction::Compare(cmp))
                        .map_err(|r| map_refusal(r, *span))?;
                }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    if lt != Type::Int || rt != Type::Int {
                        return err(
                            "lower-operation-type",
                            "ordered comparisons in an `operation` require `number` (integer)",
                            *span,
                        );
                    }
                    let cmp = match op {
                        BinOp::Lt => Compare::Lt,
                        BinOp::Le => Compare::Le,
                        BinOp::Gt => Compare::Gt,
                        BinOp::Ge => Compare::Ge,
                        _ => unreachable!(),
                    };
                    builder
                        .push(Instruction::Compare(cmp))
                        .map_err(|r| map_refusal(r, *span))?;
                }
                _ => {
                    return err(
                        "lower-operation-expr",
                        "operation expressions support comparisons, `.bytes`, and `&&`/`||`/`!`",
                        *span,
                    );
                }
            }
            Ok(Type::Bool)
        }
        other => err(
            "lower-operation-expr",
            "unsupported expression inside `operation` (use params, bound row fields, literals, `.bytes`, comparisons, and `&&`/`||`/`!`)",
            other.span(),
        ),
    }
}

fn map_refusal(refusal: exact_operation::form::Refusal, span: Span) -> LowerError {
    LowerError {
        id: "lower-operation-form",
        message: format!("invalid `operation` form: {refusal:?}"),
        span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_operation::{evaluate, Evaluation, Held, Reads, Value, Verdict};

    struct MemReads {
        id: String,
        title: String,
        archived: bool,
    }

    impl<'a> Reads<'a> for &'a MemReads {
        type Row = u32;
        type Error = core::convert::Infallible;

        fn key(
            &self,
            _collection: u16,
            terms: &[Value<'a>],
        ) -> Result<Held<Option<Self::Row>>, Self::Error> {
            match terms {
                [Value::Text(id)] if *id == self.id => Ok(Held::Yes(Some(0))),
                _ => Ok(Held::Yes(None)),
            }
        }

        fn field(&self, _row: Self::Row, field: u32) -> Option<Value<'a>> {
            match field {
                0 => Some(Value::Text(&self.id)),
                1 => Some(Value::Text(&self.title)),
                2 => Some(Value::Bool(self.archived)),
                _ => None,
            }
        }
    }

    #[test]
    fn unified_operation_compiles_validates_and_evaluates_accept_and_refuse() {
        let src = r#"shape Note
  id: string
  title: string
  archived: bool

collection notes: Note key id origin
  order (id)

operation renameNote(id: string, title: string)
  require title.bytes > 0 && title.bytes <= 200 or "bad-title"
  let note = notes.get(id) or "not-found"
  require !note.archived or "archived"
  set note.title = title

component App
  view
    text("ok")
"#;
        let file = contract_syntax::parse(src).expect("parse operation");
        let ops = compile_operations(&file).expect("compile operation");
        assert_eq!(ops.len(), 1);
        let op = &ops[0];
        assert_eq!(op.codes, ["bad-title", "not-found", "archived"]);

        let snap = MemReads {
            id: "n1".into(),
            title: "Old".into(),
            archived: false,
        };
        let snap_ref = &snap;
        let mut eval = Evaluation::new();
        let ok = evaluate(
            &op.form.form(),
            &[Value::Text("n1"), Value::Text("New")],
            &snap_ref,
            &mut eval,
        )
        .unwrap();
        assert_eq!(ok, Verdict::Changed);
        assert_eq!(eval.changes().count(), 1);

        // Empty title -> refuses with code 0 ("bad-title").
        let bad = evaluate(
            &op.form.form(),
            &[Value::Text("n1"), Value::Text("")],
            &snap_ref,
            &mut eval,
        )
        .unwrap();
        assert_eq!(bad, Verdict::Refused(0));

        // Archived note -> refuses with code 2 ("archived").
        let archived_snap = MemReads {
            id: "n1".into(),
            title: "Old".into(),
            archived: true,
        };
        let archived_ref = &archived_snap;
        let refused = evaluate(
            &op.form.form(),
            &[Value::Text("n1"), Value::Text("New")],
            &archived_ref,
            &mut eval,
        )
        .unwrap();
        assert_eq!(refused, Verdict::Refused(2));
    }

    #[test]
    fn w1_seeded_read_after_set_in_operation_is_refused() {
        let bad = r#"shape Note
  id: string
  title: string

collection notes: Note key id origin
  order (id)

operation badOrder(id: string, title: string)
  let a = notes.get(id) or "missing"
  set a.title = title
  let b = notes.get(id) or "missing"
  set b.title = title

component App
  view
    text("ok")
"#;
        let file = contract_syntax::parse(bad).expect("parse");
        let err = compile_operations(&file).expect_err("read-after-set must be refused");
        assert_eq!(err[0].id, "lower-operation-form");
    }
}
