//! Zero-opcode lowering of validated build-time static `data` bindings (`LLP 1234` D4).
//!
//! - Inside **early root `state` initializers** (`owner == None && !late`, persisted or
//!   non-persisted): emits the validated `exact_plan::Value` directly inline via the
//!   iterative emitter (`emit_value`), never emitting `LoadDerive` and never promoting
//!   authored root slots to `slot.late`.
//! - Everywhere else (derives, resources, actions, views, child/owned state, `fn` calls
//!   outside early root `slot.init`): lazily materializes **one** shared root constant
//!   derive `@data_<name>` (`owner = None`, `unsettled = false`) and emits
//!   `Opcode::LoadDerive(@data_<name>)`.
//! - Unreferenced `data` bindings emit zero derives (`0 B`).

use crate::{err, LowerError, Lowerer};
use contract_syntax::Span;
use contract_types::Ty;
use exact_plan::asm::Asm;
use exact_plan::{DerivesId, Opcode, TypesId, Value};

impl Lowerer<'_> {
    /// Emit bytecode loading static `data` binding `name` onto `asm`.
    /// Returns its resolved `Ty`.
    pub(crate) fn emit_static_data_ref(
        &mut self,
        asm: &mut Asm,
        name: &str,
        span: Span,
    ) -> Result<Ty, LowerError> {
        let Some((ty, bytes)) = self.types.shapes.static_data.get(name) else {
            return err("lower-unknown-name", format!("unknown name `{name}`"), span);
        };
        let ty = ty.clone();
        if self.in_early_root_slot_init {
            let val = Value::from_bytes(bytes).map_err(|e| LowerError {
                id: "lower-data-value",
                message: format!("failed to decode validated static data `{name}`: {e:?}"),
                span,
            })?;
            self.emit_constant_value(asm, &val, &ty, span)?;
            return Ok(ty);
        }
        let derive_id = self.ensure_static_data_derive(name, span)?;
        asm.load_derive(derive_id);
        Ok(ty)
    }

    /// Lazily materialize the single shared root constant derive `@data_<name>` for `name`.
    fn ensure_static_data_derive(
        &mut self,
        name: &str,
        span: Span,
    ) -> Result<DerivesId, LowerError> {
        if let Some(&id) = self.static_data_derives.get(name) {
            return Ok(id);
        }
        let Some((ty, bytes)) = self.types.shapes.static_data.get(name) else {
            return err("lower-unknown-name", format!("unknown name `{name}`"), span);
        };
        let ty = ty.clone();
        let val = Value::from_bytes(bytes).map_err(|e| LowerError {
            id: "lower-data-value",
            message: format!("failed to decode validated static data `{name}`: {e:?}"),
            span,
        })?;
        let ty_id = self.ty_id(&ty)?;
        let mut asm = Asm::new();
        self.emit_constant_value(&mut asm, &val, &ty, span)?;
        let code = self.b.code(asm);
        let derive_name = format!("@data_{name}");
        let id = self.b.derive(&derive_name, ty_id, code);
        self.static_data_derives.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Emit `exact_plan::Value` directly as Plan VM bytecode using an explicit stack
    /// (bypassing `MAX_FN_STEPS` and native call-stack depth limits).
    pub(crate) fn emit_constant_value(
        &mut self,
        asm: &mut Asm,
        value: &Value,
        ty: &Ty,
        span: Span,
    ) -> Result<(), LowerError> {
        enum Task<'a> {
            Val(&'a Value, Ty),
            WrapSome,
            MakeList(u32),
            MakeRecord(TypesId),
        }

        let mut stack = vec![Task::Val(value, ty.clone())];
        while let Some(task) = stack.pop() {
            match task {
                Task::WrapSome => {
                    asm.simple(Opcode::Some);
                }
                Task::MakeList(len) => {
                    asm.list(len);
                }
                Task::MakeRecord(ty_id) => {
                    asm.record(ty_id);
                }
                Task::Val(v, t) => match (v, &t) {
                    (Value::Number(n), _) => {
                        asm.number(*n);
                    }
                    (Value::Bool(b), _) => {
                        asm.bool(*b);
                    }
                    (Value::Unit, _) => {
                        asm.simple(Opcode::Unit);
                    }
                    (val, _) if val.is_str() => {
                        let id = self.b.str(val.as_str().unwrap_or_default());
                        asm.str(id);
                    }
                    (Value::Option(None), _) => {
                        asm.simple(Opcode::None);
                    }
                    (Value::Option(Some(inner)), Ty::Option(inner_ty)) => {
                        stack.push(Task::WrapSome);
                        stack.push(Task::Val(inner, (**inner_ty).clone()));
                    }
                    (Value::List(items), Ty::List(elem_ty) | Ty::BoundedList(elem_ty, _)) => {
                        let len = u32::try_from(items.len()).map_err(|_| LowerError {
                            id: "lower-data-list-size",
                            message: "static data list exceeds u32::MAX elements".into(),
                            span,
                        })?;
                        stack.push(Task::MakeList(len));
                        for item in items.iter().rev() {
                            stack.push(Task::Val(item, (**elem_ty).clone()));
                        }
                    }
                    (Value::Record(fields), Ty::Record(shape_name)) => {
                        let ty_id = self.ty_id(&t)?;
                        let field_tys: Vec<Ty> = self
                            .types
                            .shapes
                            .map
                            .get(shape_name)
                            .map(|fs| fs.iter().map(|(_, ft)| ft.clone()).collect())
                            .unwrap_or_default();
                        if field_tys.len() != fields.len() {
                            return err(
                                "lower-data-shape",
                                format!(
                                    "static data record field count mismatch for `{shape_name}`"
                                ),
                                span,
                            );
                        }
                        stack.push(Task::MakeRecord(ty_id));
                        for (val, fty) in fields.iter().zip(field_tys).rev() {
                            stack.push(Task::Val(val, fty));
                        }
                    }
                    (Value::Record(fields), Ty::TaggedEnum(enum_name)) => {
                        let ty_id = self.ty_id(&t)?;
                        let field_tys: Vec<Ty> = self
                            .types
                            .shapes
                            .enum_record_fields(enum_name)
                            .map(|fs| fs.into_iter().map(|(_, ft)| ft).collect())
                            .unwrap_or_default();
                        if field_tys.len() != fields.len() {
                            return err(
                                "lower-data-shape",
                                format!(
                                    "static data tagged enum field count mismatch for `{enum_name}`"
                                ),
                                span,
                            );
                        }
                        stack.push(Task::MakeRecord(ty_id));
                        for (val, fty) in fields.iter().zip(field_tys).rev() {
                            stack.push(Task::Val(val, fty));
                        }
                    }
                    _ => {
                        return err(
                            "lower-data-value",
                            format!("cannot emit static data value of type `{t}`"),
                            span,
                        );
                    }
                },
            }
        }
        Ok(())
    }
}
