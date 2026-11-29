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
            .chain(class.elements.iter().filter_map(|e| match e {
                ClassElement::Field { captured_key, .. } => *captured_key,
                _ => None,
            }))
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
        let has_private_methods = class.elements.iter().any(|e| {
            matches!(
                e,
                ClassElement::Method {
                    key: Key::Private(_),
                    is_static: false,
                    ..
                }
            )
        });
        let inline_init = if class.heritage.is_none() && !has_private_methods {
            class.initializer.as_ref().map(|init| {
                let mut names: Vec<&'a str> = Vec::new();
                for stmt in &init.body {
                    let StmtKind::Expr(Expr {
                        kind: ExprKind::DefineField(obj, Key::Named(field_name), val),
                        ..
                    }) = &stmt.kind
                    else {
                        break;
                    };
                    if !matches!(obj.kind, ExprKind::Local(id) if Some(id) == init.receiver) {
                        break;
                    }
                    if field_name == "__proto__"
                        || names.contains(&field_name.as_str())
                        || names.len() >= 63
                    {
                        break;
                    }
                    if !matches!(
                        val.kind,
                        ExprKind::Undefined
                            | ExprKind::Null
                            | ExprKind::Bool(_)
                            | ExprKind::Number(_)
                            | ExprKind::String(_)
                    ) {
                        break;
                    }
                    names.push(field_name.as_str());
                }
                let prefix_len = names.len();
                let shape = if prefix_len > 0 {
                    self.shape(names.into_iter())
                } else {
                    0
                };
                (init, prefix_len, shape)
            })
        } else {
            None
        };
        let ctor = if let Some(function) = &class.constructor {
            self.closure_with_init(function, inline_init)?
        } else if let Some((init, prefix_len, initial_shape)) = inline_init {
            self.synthetic_ctor_with_init(&class.name, init, prefix_len, initial_shape)?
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
        if inline_init.is_none() {
            if let Some(init) = &class.initializer {
                let f = self.closure(init)?;
                self.call_core(b"\0classInitializer", &[value, f]);
            }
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
        let cell = self.uses_cell(id);
        let initial = if symbol.lexical {
            self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY])
        } else if cell {
            self.value(Op::LoadUndef, &[])
        } else {
            return;
        };
        if cell {
            let reg = self.frame().locals[&id];
            self.emit(Op::NewCell, &[reg, initial]);
        } else {
            self.write(id, initial);
        }
    }

    pub(super) fn define_field(&mut self, owner: Reg, key: &Key, name: Reg, value: Reg) -> Reg {
        if matches!(key, Key::Private(_)) {
            self.call_core(b"\0privateField", &[owner, name, value])
        } else {
            self.emit(Op::DefineField, &[owner, name, value]);
            value
        }
    }
}
