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
        } else if symbol.captured {
            self.value(Op::LoadUndef, &[])
        } else {
            return;
        };
        if self.m.symbols[id].captured {
            let reg = self.frame().locals[&id];
            self.emit(Op::Move, &[reg, initial]);
        } else {
            self.write(id, initial);
        }
    }

    pub(super) fn define_field(&mut self, owner: Reg, key: &Key, name: Reg, value: Reg) -> Reg {
        let helper = if matches!(key, Key::Private(_)) {
            b"\0privateField".as_slice()
        } else {
            b"\0publicField".as_slice()
        };
        self.call_core(helper, &[owner, name, value])
    }
}
