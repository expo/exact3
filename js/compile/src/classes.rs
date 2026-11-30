use super::*;

enum StaticElement<'a> {
    Field(&'a Key, Reg, &'a Expr),
    Block(&'a [Stmt]),
}

impl<'a> Compiler<'a> {
    pub(super) fn class(&mut self, class: &'a Class) -> Result<Reg> {
        for id in [Some(class.value), Some(class.prototype), class.binding]
            .into_iter()
            .flatten()
            .chain(class.heritage.iter().map(|(id, _)| *id))
            .chain(class.private_names.iter().map(|(_, id)| *id))
        {
            self.fresh_class_binding(id);
        }
        let parent = if let Some((id, parent)) = &class.heritage {
            let parent = self.expr(parent)?;
            self.write(*id, parent);
            parent
        } else {
            self.value(Op::LoadUndef, &[])
        };
        for (name, id) in &class.private_names {
            let name = self.text(name.as_bytes());
            let key = self.call_core(b"\0privateName", &[name]);
            self.write(*id, key);
        }
        let ctor = if let Some(function) = &class.constructor {
            self.closure(function)?
        } else {
            self.value(Op::LoadUndef, &[])
        };
        let name = self.text(class.name.as_bytes());
        let value = if class.heritage.is_some() {
            let present = self.value(Op::LoadBool, &[1]);
            self.call_core(b"\0classDefinition", &[ctor, parent, name, present])
        } else {
            self.call_core(b"\0classDefinition", &[ctor, parent, name])
        };
        let prototype = self.get(value, "prototype");
        self.write(class.value, value);
        self.write(class.prototype, prototype);

        let mut static_elements = Vec::new();
        for element in &class.elements {
            match element {
                ClassElement::Method {
                    key,
                    accessor,
                    is_static,
                    function,
                } => {
                    let placement = match (*is_static, matches!(key, Key::Private(_))) {
                        (_, false) => 0,
                        (true, true) => 1,
                        (false, true) => 2,
                    };
                    let owner = if *is_static || placement == 2 {
                        value
                    } else {
                        prototype
                    };
                    let name = self.property_name(key)?;
                    let function = self.closure(function)?;
                    let kind = self.value(
                        Op::LoadInt,
                        &[match accessor {
                            None => 0,
                            Some(true) => 1,
                            Some(false) => 2,
                        }],
                    );
                    let placement = self.value(Op::LoadInt, &[placement]);
                    self.call_core(b"\0classMethod", &[owner, name, function, kind, placement]);
                }
                ClassElement::Field {
                    key,
                    captured_key,
                    static_value,
                } => {
                    if let Some(id) = captured_key {
                        self.fresh_class_binding(*id);
                    }
                    let name = self.property_name(key)?;
                    if let Some(id) = captured_key {
                        self.write(*id, name);
                    }
                    if let Some(init) = static_value {
                        static_elements.push(StaticElement::Field(key, name, init));
                    }
                }
                ClassElement::Block(body) => static_elements.push(StaticElement::Block(body)),
            }
        }
        if let Some(binding) = class.binding {
            self.write(binding, value);
        }
        if let Some(init) = &class.initializer {
            let f = self.closure(init)?;
            self.call_core(b"\0classInitializer", &[value, f]);
        }
        for element in static_elements {
            match element {
                StaticElement::Field(key, name, init) => {
                    let init = self.expr(init)?;
                    self.define_field(value, key, name, init);
                }
                StaticElement::Block(body) => self.block(body)?,
            }
        }
        Ok(value)
    }

    fn fresh_class_binding(&mut self, id: Id) {
        let symbol = &self.m.symbols[id];
        let initial = if symbol.lexical {
            self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY])
        } else if self.in_cell(id) {
            self.value(Op::LoadUndef, &[])
        } else {
            return;
        };
        if self.in_cell(id) {
            let reg = self.frame().locals[&id];
            self.emit(Op::NewCell, &[reg, initial]);
        } else {
            self.write(id, initial);
        }
    }

    /// How many statements from the first of `ss` are one run of fields
    /// (LLP 1189 §12.5): definitions on one object of distinct plain names
    /// whose initialisers are constants. No program can tell whether a
    /// constant was evaluated before or after an earlier field was defined,
    /// so one instruction defines the run from its values. A run is at most
    /// the 64 properties a shape names.
    pub(super) fn field_run(&self, ss: &'a [Stmt]) -> usize {
        fn constant(x: &Expr) -> bool {
            match &x.kind {
                ExprKind::Number(_)
                | ExprKind::String(_)
                | ExprKind::Bool(_)
                | ExprKind::Null
                | ExprKind::Undefined => true,
                ExprKind::Unary(op, inner) => op == "void" && constant(inner),
                _ => false,
            }
        }
        if self.helpers || self.seeded(|s| s.field_helper) {
            return 0;
        }
        let any = self.seeded(|s| s.field_runs_any);
        let mut names: Vec<&str> = vec![];
        let mut receiver = None;
        for s in ss.iter().take(64) {
            let StmtKind::Expr(x) = &s.kind else { break };
            let ExprKind::DefineField(object, Key::Named(name), value) = &x.kind else {
                break;
            };
            let ExprKind::Local(id) = object.kind else {
                break;
            };
            if receiver.is_some_and(|r| r != id)
                || names.contains(&name.as_str())
                || !(any || constant(value))
            {
                break;
            }
            receiver = Some(id);
            names.push(name);
        }
        names.len()
    }

    /// Defines the run of fields `fields`, which `field_run` measured.
    pub(super) fn define_fields(&mut self, fields: &'a [Stmt]) -> Result<()> {
        let parts = fields.iter().map(|s| match &s.kind {
            StmtKind::Expr(Expr {
                kind: ExprKind::DefineField(object, Key::Named(name), value),
                ..
            }) => (object, name.as_str(), value),
            _ => unreachable!("a run holds field definitions"),
        });
        // An error the instruction throws names the run it defines.
        let run = Span {
            start: fields[0].span.start,
            end: fields[fields.len() - 1].span.end,
        };
        let previous = self.position.replace(run);
        let shape = self.shape(parts.clone().map(|(_, name, _)| name));
        let object = self.expr(parts.clone().next().unwrap().0)?;
        let base = self.regs(fields.len() as u32);
        for (i, (_, _, value)) in parts.enumerate() {
            let value = self.expr(value)?;
            self.into(value, base + i as u32);
        }
        self.emit(
            Op::DefineFields,
            &[object, shape, base, fields.len() as u32],
        );
        self.position = previous;
        Ok(())
    }

    pub(super) fn define_field(&mut self, owner: Reg, key: &Key, name: Reg, value: Reg) -> Reg {
        if !self.helpers && !self.seeded(|s| s.field_helper) {
            let op = if matches!(key, Key::Private(_)) {
                Op::PrivateField
            } else {
                Op::DefineField
            };
            self.emit(op, &[owner, name, value]);
            return value;
        }
        let helper = if matches!(key, Key::Private(_)) {
            b"\0privateField".as_slice()
        } else {
            b"\0publicField".as_slice()
        };
        self.call_core(helper, &[owner, name, value])
    }
}
