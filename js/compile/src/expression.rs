use super::*;
pub(super) enum Place {
    Binding(Id),
    Global(Reg, String),
    Named(Reg, String),
    Index(Reg, Reg),
    Private(Reg, Reg),
}
impl<'a> Compiler<'a> {
    fn place(&mut self, x: &'a Expr) -> Result<Place> {
        match &x.kind {
            ExprKind::Local(i) => Ok(Place::Binding(*i)),
            ExprKind::Global(n) => {
                let object = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                Ok(Place::Global(object, n.clone()))
            }
            ExprKind::Member(obj, k) => {
                let obj = self.expr(obj)?;
                self.member_place(obj, k)
            }
            _ => self.err(x.span, "Expected a writable reference"),
        }
    }
    fn member_place(&mut self, object: Reg, key: &'a Key) -> Result<Place> {
        Ok(match key {
            Key::Named(name) => Place::Named(object, name.clone()),
            Key::Computed(key) => Place::Index(object, self.expr(key)?),
            Key::Private(id) => Place::Private(object, self.read(*id)),
        })
    }
    pub(super) fn assignment_place(&mut self, x: &'a Expr) -> Result<Place> {
        let literal = matches!(&x.kind, ExprKind::Member(_, Key::Computed(key))
            if matches!(key.kind, ExprKind::Number(_) | ExprKind::String(_)));
        Ok(match self.place(x)? {
            #[cfg(test)]
            Place::Index(object, key) if self.eager_key_conversion => {
                Place::Index(object, self.call_core(b"\0propertyKey", &[key]))
            }
            Place::Index(object, key) if !literal => Place::Index(object, self.property_key(key)),
            place => place,
        })
    }
    /// ToPropertyKey of a computed key before the right-hand side runs: only
    /// an object's conversion can be observed, so a primitive key is kept
    /// and the store converts it.
    fn property_key(&mut self, key: Reg) -> Reg {
        let out = self.reg();
        self.emit(Op::Move, &[out, key]);
        let object = self.value(Op::IsObject, &[out]);
        let primitive = self.jump(Op::JumpIfFalse, &[object]);
        let converted = self.call_core(b"\0propertyKey", &[out]);
        self.emit(Op::Move, &[out, converted]);
        self.here(primitive);
        out
    }
    pub(super) fn assign_existing(&mut self, reference: &'a Expr, value: Reg) -> Result<()> {
        let place = self.assignment_place(reference)?;
        self.store(&place, value);
        Ok(())
    }
    fn read_place(&mut self, p: &Place) -> Reg {
        match p {
            Place::Binding(id) => self.read(*id),
            Place::Global(_, name) => self.global(name, false),
            Place::Named(o, k) => self.get(*o, k),
            Place::Index(o, k) => self.value(Op::GetElem, &[*o, *k]),
            Place::Private(o, k) => self.call_core(b"\0privateGet", &[*o, *k]),
        }
    }
    pub(super) fn store(&mut self, p: &Place, v: Reg) {
        match p {
            Place::Binding(id) if self.m.symbols[*id].immutable => {
                let err = self.error("TypeError", "Assignment to a constant binding");
                self.emit(Op::Throw, &[err])
            }
            Place::Binding(id) => {
                if self.m.symbols[*id].lexical {
                    self.read(*id);
                }
                self.write(*id, v)
            }
            Place::Global(object, name) => {
                let key = self.text(name.as_bytes());
                let has = self.value(Op::HasProperty, &[key, *object]);
                let found = self.jump(Op::JumpIfTrue, &[has]);
                let error = self.error("ReferenceError", &format!("{name} is not defined"));
                self.emit(Op::Throw, &[error]);
                self.here(found);
                self.set(*object, name, v);
            }
            Place::Named(o, k) => self.set(*o, k, v),
            Place::Index(o, k) => self.emit(Op::SetElem, &[*o, *k, v]),
            Place::Private(o, k) => {
                self.call_core(b"\0privateSet", &[*o, *k, v]);
            }
        }
    }
    fn binary(&mut self, op: &str, a: Reg, b: Reg, span: Span) -> Result<Reg> {
        use Op::*;
        if op == "**" {
            return Ok(self.call_core(b"\0power", &[a, b]));
        }
        let opcode = match op {
            "+" => Add,
            "-" => Sub,
            "*" => Mul,
            "/" => Div,
            "%" => Mod,
            "&" => BitAnd,
            "|" => BitOr,
            "^" => BitXor,
            "<<" => Shl,
            ">>" => Shr,
            ">>>" => UShr,
            "==" | "!=" => Eq,
            "===" | "!==" => StrictEq,
            "<" => Lt,
            "<=" => Le,
            ">" => Gt,
            ">=" => Ge,
            "in" => HasProperty,
            "instanceof" => InstanceOf,
            _ => return self.err(span, format!("Unsupported operator {op}")),
        };
        let r = self.value(opcode, &[a, b]);
        Ok(if matches!(op, "!=" | "!==") {
            self.value(Not, &[r])
        } else {
            r
        })
    }
    fn short(&mut self, op: &str, v: Reg) -> Option<Patch> {
        Some(match op {
            "&&" => self.jump(Op::JumpIfFalse, &[v]),
            "||" => self.jump(Op::JumpIfTrue, &[v]),
            "??" => {
                let n = self.value(Op::LoadNull, &[]);
                let nullish = self.value(Op::Eq, &[n, v]);
                self.jump(Op::JumpIfFalse, &[nullish])
            }
            _ => return None,
        })
    }
    fn arguments(&mut self, prefix: &[Reg], args: &'a [Expr]) -> Result<(Reg, u32)> {
        let n = (prefix.len() + args.len()) as u32;
        let base = self.regs(n);
        for (i, &r) in prefix.iter().enumerate() {
            self.emit(Op::Move, &[base + i as u32, r]);
        }
        for (i, x) in args.iter().enumerate() {
            let r = self.expr(x)?;
            self.emit(Op::Move, &[base + (prefix.len() + i) as u32, r]);
        }
        Ok((base, n))
    }
    fn spread_arguments(&mut self, prefix: &[Reg], args: &'a [Expr]) -> Result<Reg> {
        let array = self.value(Op::NewArray, &[]);
        for value in prefix {
            self.emit(Op::ArrayPush, &[array, *value]);
        }
        for argument in args {
            self.append_element(array, argument)?;
        }
        Ok(array)
    }
    fn append_element(&mut self, array: Reg, element: &'a Expr) -> Result<()> {
        if let ExprKind::Spread(value) = &element.kind {
            let value = self.expr(value)?;
            self.call_core(b"\0appendIterable", &[array, value]);
        } else {
            let value = self.expr(element)?;
            self.emit(Op::ArrayPush, &[array, value]);
        }
        Ok(())
    }
    fn has_spread(args: &[Expr]) -> bool {
        args.iter()
            .any(|argument| matches!(argument.kind, ExprKind::Spread(_)))
    }
    fn construct(&mut self, target: Reg, new_target: Reg, args: &'a [Expr]) -> Result<Reg> {
        if Self::has_spread(args) {
            let args = self.spread_arguments(&[], args)?;
            return Ok(self.call_core(b"\0constructArray", &[target, new_target, args]));
        }
        let (base, n) = self.arguments(&[target, new_target], args)?;
        let key = self.string(b"\0construct");
        let helper = self.value(Op::CoreGlobal, &[key]);
        Ok(self.value(Op::Call, &[helper, base, n]))
    }
    fn super_member(
        &mut self,
        base: &'a Expr,
        receiver: &'a Expr,
        key: &'a Key,
    ) -> Result<(Reg, Reg)> {
        let class = self.expr(base)?;
        let proto = self.call_core(b"\0superBase", &[class]);
        let receiver = self.expr(receiver)?;
        let key = match key {
            Key::Named(n) => self.text(n.as_bytes()),
            Key::Computed(k) => self.expr(k)?,
            Key::Private(_) => unreachable!("private super member"),
        };
        Ok((self.value(Op::GetSuper, &[proto, key, receiver]), receiver))
    }
    fn call_target(&mut self, callee: &'a Expr) -> Result<(Reg, Reg)> {
        if let ExprKind::Chain(expression) = &callee.kind {
            return self.chain(expression, false);
        }
        if let ExprKind::SuperMember(base, receiver, key) = &callee.kind {
            return self.super_member(base, receiver, key);
        }
        if let ExprKind::Member(..) = &callee.kind {
            let place = self.place(callee)?;
            let receiver = match place {
                Place::Named(r, _) | Place::Index(r, _) | Place::Private(r, _) => r,
                _ => unreachable!(),
            };
            Ok((self.read_place(&place), receiver))
        } else {
            Ok((self.expr(callee)?, self.value(Op::LoadUndef, &[])))
        }
    }

    fn call_value(
        &mut self,
        target: Reg,
        receiver: Reg,
        prefix: &[Reg],
        args: &'a [Expr],
    ) -> Result<Reg> {
        if Self::has_spread(args) {
            let args = self.spread_arguments(prefix, args)?;
            Ok(self.call_core(b"\0callArray", &[target, receiver, args]))
        } else {
            let (base, n) = self.arguments(prefix, args)?;
            Ok(self.value(Op::CallMethod, &[target, receiver, base, n]))
        }
    }

    fn call(&mut self, callee: &'a Expr, args: &'a [Expr], new: bool) -> Result<Reg> {
        let (target, receiver) = self.call_target(callee)?;
        if new {
            self.construct(target, target, args)
        } else {
            self.call_value(target, receiver, &[], args)
        }
    }
    fn chain(&mut self, expression: &'a Expr, delete: bool) -> Result<(Reg, Reg)> {
        let mut short = Vec::new();
        let result = if delete {
            self.value(Op::LoadBool, &[1])
        } else {
            self.value(Op::LoadUndef, &[])
        };
        let receiver = self.value(Op::LoadUndef, &[]);
        let (value, base) = self.chain_part(expression, &mut short, delete)?;
        self.emit(Op::Move, &[result, value]);
        if let Some(base) = base {
            self.emit(Op::Move, &[receiver, base]);
        }
        for patch in short {
            self.here(patch);
        }
        Ok((result, receiver))
    }

    fn chain_part(
        &mut self,
        expression: &'a Expr,
        short: &mut Vec<Patch>,
        delete: bool,
    ) -> Result<(Reg, Option<Reg>)> {
        match &expression.kind {
            ExprKind::Member(object, key) | ExprKind::OptionalMember(object, key) => {
                let (object, _) = self.chain_part(object, short, false)?;
                if matches!(expression.kind, ExprKind::OptionalMember(..)) {
                    short.push(self.jump_if_nullish(object));
                }
                let place = self.member_place(object, key)?;
                if delete {
                    Ok((self.delete_place(&place, expression.span)?, None))
                } else {
                    Ok((self.read_place(&place), Some(object)))
                }
            }
            ExprKind::Call(callee, args, false) | ExprKind::OptionalCall(callee, args) => {
                let (callee, receiver) = self.chain_part(callee, short, false)?;
                if matches!(expression.kind, ExprKind::OptionalCall(..)) {
                    short.push(self.jump_if_nullish(callee));
                }
                let receiver = receiver.unwrap_or_else(|| self.value(Op::LoadUndef, &[]));
                let result = self.call_value(callee, receiver, &[], args)?;
                Ok((
                    if delete {
                        self.value(Op::LoadBool, &[1])
                    } else {
                        result
                    },
                    None,
                ))
            }
            ExprKind::SuperMember(base, receiver, key) => {
                let (value, receiver) = self.super_member(base, receiver, key)?;
                Ok((value, Some(receiver)))
            }
            ExprKind::Chain(expression) => {
                let (value, receiver) = self.chain(expression, delete)?;
                Ok((value, Some(receiver)))
            }
            _ => {
                let value = self.expr(expression)?;
                Ok((
                    if delete {
                        self.value(Op::LoadBool, &[1])
                    } else {
                        value
                    },
                    None,
                ))
            }
        }
    }

    fn jump_if_nullish(&mut self, value: Reg) -> Patch {
        let null = self.value(Op::LoadNull, &[]);
        let nullish = self.value(Op::Eq, &[value, null]);
        self.jump(Op::JumpIfTrue, &[nullish])
    }

    fn delete_place(&mut self, place: &Place, span: Span) -> Result<Reg> {
        Ok(match place {
            Place::Named(object, name) => {
                let key = self.string(name.as_bytes());
                self.value(Op::DeleteProp, &[*object, key])
            }
            Place::Index(object, key) => self.value(Op::DeleteElem, &[*object, *key]),
            _ => return self.err(span, "Cannot delete the reference"),
        })
    }

    fn template_strings(&mut self, parts: &[TemplatePart]) -> Reg {
        let next = self.p.globals;
        let slot = *self
            .templates
            .entry(parts.as_ptr() as usize)
            .or_insert(next);
        if slot == next {
            self.p.globals += 1;
        }
        let strings = self.value(Op::LoadGlobal, &[slot]);
        let ready = self.jump(Op::JumpIfTrue, &[strings]);
        let cooked = self.value(Op::NewArray, &[]);
        let raw = self.value(Op::NewArray, &[]);
        for part in parts {
            let cooked_string = match &part.cooked {
                Some(cooked) => self.text(cooked),
                None => self.value(Op::LoadUndef, &[]),
            };
            self.emit(Op::ArrayPush, &[cooked, cooked_string]);
            let raw_string = self.text(&part.raw);
            self.emit(Op::ArrayPush, &[raw, raw_string]);
        }
        let object = self.call_core(b"\0templateObject", &[cooked, raw]);
        self.emit(Op::StoreGlobal, &[slot, object]);
        self.emit(Op::Move, &[strings, object]);
        self.here(ready);
        strings
    }
    pub(super) fn property_name(&mut self, key: &'a Key) -> Result<Reg> {
        match key {
            Key::Named(name) => Ok(self.text(name.as_bytes())),
            Key::Computed(key) => {
                let key = self.expr(key)?;
                Ok(self.call_core(b"\0propertyKey", &[key]))
            }
            Key::Private(id) => Ok(self.read(*id)),
        }
    }
    pub(super) fn define_accessor(
        &mut self,
        obj: Reg,
        key: Reg,
        f: Reg,
        getter: bool,
        enumerable: bool,
    ) {
        let getter = self.value(Op::LoadBool, &[u32::from(getter)]);
        let enumerable = self.value(Op::LoadBool, &[u32::from(enumerable)]);
        self.call_core(b"\0accessor", &[obj, key, f, getter, enumerable]);
    }
    fn object_literal(&mut self, fields: &'a [ObjectEntry]) -> Result<Reg> {
        let dynamic = fields
            .iter()
            .any(|field| !matches!(field, ObjectEntry::Property(Key::Named(_), _, None)));
        let shape = self.shape(fields.iter().filter_map(|field| match field {
            ObjectEntry::Property(Key::Named(name), _, None) if !dynamic => Some(name.as_str()),
            _ => None,
        }));
        let object = self.value(Op::NewObject, &[shape]);
        let base = self.frame().next;
        for field in fields {
            self.frame().next = base;
            match field {
                ObjectEntry::Property(key, value, accessor) if dynamic => {
                    let infer_name = matches!(key, Key::Computed(_))
                        && matches!(&value.kind,
                        ExprKind::Function(function) if function.display_name.is_empty());
                    let key = self.property_name(key)?;
                    let value = self.expr(value)?;
                    if infer_name {
                        let kind = self.value(
                            Op::LoadInt,
                            &[match accessor {
                                None => 0,
                                Some(true) => 1,
                                Some(false) => 2,
                            }],
                        );
                        self.call_core(b"\0memberName", &[value, key, kind]);
                    }
                    if let Some(getter) = accessor {
                        self.define_accessor(object, key, value, *getter, true);
                    } else {
                        self.call_core(b"\0publicField", &[object, key, value]);
                    }
                }
                ObjectEntry::Property(Key::Named(key), value, None) => {
                    let value = self.expr(value)?;
                    self.set(object, key, value);
                }
                ObjectEntry::Spread(source) => {
                    let source = self.expr(source)?;
                    #[cfg(test)]
                    let seed = self.spread_seed;
                    #[cfg(not(test))]
                    let seed: Option<bool> = None;
                    match seed {
                        Some(false) => {
                            self.call_core(b"\0copyDataProperties", &[object, source]);
                        }
                        Some(true) => self.emit(Op::SpreadObject, &[source, object]),
                        None => self.emit(Op::SpreadObject, &[object, source]),
                    }
                }
                ObjectEntry::Prototype(value) => {
                    let value = self.expr(value)?;
                    self.call_core(b"\0protoLiteral", &[object, value]);
                }
                ObjectEntry::Property(..) => unreachable!(),
            }
        }
        Ok(object)
    }
    pub(super) fn expr(&mut self, x: &'a Expr) -> Result<Reg> {
        let previous = self.position.replace(x.span);
        let result = self.expression(x);
        self.position = previous;
        result
    }
    fn expression(&mut self, x: &'a Expr) -> Result<Reg> {
        Ok(match &x.kind {
            ExprKind::Number(n) => self.number(*n),
            ExprKind::String(b) => self.text(b),
            ExprKind::BigInt(hex) => {
                let k = self.string(hex);
                self.value(Op::BigIntLiteral, &[k])
            }
            ExprKind::RegExp(pattern, flags) => {
                let pattern = self.string(pattern);
                let flags = self.string(flags);
                self.value(Op::RegExpLiteral, &[pattern, flags])
            }
            ExprKind::Bool(b) => self.value(Op::LoadBool, &[*b as u32]),
            ExprKind::Null => self.value(Op::LoadNull, &[]),
            ExprKind::Undefined => self.value(Op::LoadUndef, &[]),
            ExprKind::Local(id) => self.read(*id),
            ExprKind::Global(n) => self.global(n, false),
            ExprKind::Function(f) => self.closure(f)?,
            ExprKind::Object(fields) => self.object_literal(fields)?,
            ExprKind::Array(xs) => {
                let arr = self.value(Op::NewArray, &[]);
                // Each element's temporaries are released once it is stored.
                let base = self.frame().next;
                for x in xs {
                    if let Some(x) = x {
                        self.append_element(arr, x)?;
                    } else {
                        self.emit(Op::ArrayHole, &[arr])
                    }
                    self.frame().next = base;
                }
                arr
            }
            ExprKind::Spread(_) => return self.err(x.span, "Spread needs an argument or literal"),
            ExprKind::TaggedTemplate(tag, parts, values) => {
                let (tag, receiver) = self.call_target(tag)?;
                let strings = self.template_strings(parts);
                self.call_value(tag, receiver, &[strings], values)?
            }
            ExprKind::Template(parts) => {
                let mut parts = parts.iter();
                let mut val = self.expr(parts.next().unwrap())?;
                for part in parts {
                    let r = self.expr(part)?;
                    val = self.value(Op::StrConcat, &[val, r]);
                }
                val
            }
            ExprKind::Member(object, key) => match (&object.kind, key) {
                (ExprKind::Local(id), Key::Named(name))
                    if name == "length" && self.frame().lazy_arguments == Some(*id) =>
                {
                    self.lazy_argument_count(*id)
                }
                _ => {
                    let p = self.place(x)?;
                    self.read_place(&p)
                }
            },
            ExprKind::Call(c, args, new) => self.call(c, args, *new)?,
            ExprKind::Chain(expression) => self.chain(expression, false)?.0,
            ExprKind::OptionalMember(..) | ExprKind::OptionalCall(..) => {
                return self.err(x.span, "Optional operation needs its chain");
            }
            ExprKind::SuperMember(base, receiver, key) => self.super_member(base, receiver, key)?.0,
            ExprKind::SuperCall {
                parent,
                receiver,
                new_target,
                class,
                args,
            } => {
                // §13.3.7.1: the super constructor is the class's current
                // [[Prototype]], read when super() is evaluated.
                let _ = parent;
                let class = self.read(*class);
                let target = self.call_core(b"\0superBase", &[class]);
                let new_target = self.read(*new_target);
                let obj = self.construct(target, new_target, args)?;
                let prior = self.raw_read(*receiver);
                self.call_core(b"\0bindDerivedThis", &[prior]);
                self.write(*receiver, obj);
                self.call_core(b"\0initializeInstance", &[class, obj]);
                obj
            }
            ExprKind::CheckedThis(id) => {
                let object = self.raw_read(*id);
                self.call_core(b"\0checkedThis", &[object])
            }
            ExprKind::PrivateIn(id, object) => {
                let key = self.read(*id);
                let object = self.expr(object)?;
                self.call_core(b"\0privateHas", &[object, key])
            }
            ExprKind::DefineField(object, key, value) => {
                let object = self.expr(object)?;
                let name = self.property_name(key)?;
                let value = self.expr(value)?;
                self.define_field(object, key, name, value)
            }
            ExprKind::Class(class) => self.class(class)?,
            ExprKind::Yield(value, delegate) => self.yield_expr(value.as_deref(), *delegate)?,
            ExprKind::Await(value) => {
                let value = self.expr(value)?;
                self.await_value(value)
            }
            ExprKind::DynamicImport {
                root,
                request,
                options,
            } => self.dynamic_import(*root, *request, options.as_deref(), x.span)?,
            ExprKind::Conditional(c, a, b) => {
                let c = self.expr(c)?;
                let alt = self.jump(Op::JumpIfFalse, &[c]);
                let a = self.expr(a)?;
                let r = self.value(Op::Move, &[a]);
                let end = self.jump(Op::Jump, &[]);
                self.here(alt);
                let b = self.expr(b)?;
                self.emit(Op::Move, &[r, b]);
                self.here(end);
                r
            }
            ExprKind::Sequence(xs) => {
                let mut r = 0;
                for x in xs {
                    r = self.expr(x)?
                }
                r
            }
            ExprKind::Unary(op, arg) if op == "delete" => match &arg.kind {
                ExprKind::Member(..) => {
                    let place = self.place(arg)?;
                    self.delete_place(&place, arg.span)?
                }
                ExprKind::Chain(expression) => self.chain(expression, true)?.0,
                _ => {
                    self.expr(arg)?;
                    self.value(Op::LoadBool, &[1])
                }
            },
            ExprKind::Unary(op, arg) => {
                let r = match (&arg.kind, op.as_str()) {
                    (ExprKind::Global(n), "typeof") => self.global(n, true),
                    _ => self.expr(arg)?,
                };
                match op.as_str() {
                    "!" => self.value(Op::Not, &[r]),
                    "-" => self.value(Op::Neg, &[r]),
                    "+" => self.value(Op::ToNumber, &[r]),
                    "~" => self.value(Op::BitNot, &[r]),
                    "typeof" => self.value(Op::TypeOf, &[r]),
                    "void" => self.value(Op::LoadUndef, &[]),
                    _ => return self.err(x.span, "Unsupported unary operator"),
                }
            }
            ExprKind::Binary(op, a, b) => {
                let a = self.expr(a)?;
                if let Some(skip) = self.short(op, a) {
                    let b = self.expr(b)?;
                    self.emit(Op::Move, &[a, b]);
                    self.here(skip);
                    a
                } else {
                    let b = self.expr(b)?;
                    self.binary(op, a, b, x.span)?
                }
            }
            ExprKind::Destructure(pattern, rhs) => {
                let value = self.expr(rhs)?;
                self.bind(pattern, value)?;
                value
            }
            ExprKind::Assign(op, lhs, rhs) => {
                let p = self.assignment_place(lhs)?;
                if op == "=" {
                    let r = self.expr(rhs)?;
                    self.store(&p, r);
                    r
                } else {
                    let op = op.trim_end_matches('=');
                    let old = self.read_place(&p);
                    if let Some(skip) = self.short(op, old) {
                        let r = self.expr(rhs)?;
                        self.store(&p, r);
                        self.emit(Op::Move, &[old, r]);
                        self.here(skip);
                        old
                    } else {
                        let r = self.expr(rhs)?;
                        let result = self.binary(op, old, r, x.span)?;
                        self.store(&p, result);
                        result
                    }
                }
            }
            ExprKind::Update(op, x, prefix) => {
                let p = self.assignment_place(x)?;
                let old = self.read_place(&p);
                // ToNumeric keeps a BigInt, and the step is taken in the
                // operand's type (ECMA-262 13.4.2.1).
                let old = self.value(Op::ToNumeric, &[old]);
                let one = self.number(1.);
                let step = if op == "++" {
                    Op::Increment
                } else {
                    Op::Decrement
                };
                let new = self.value(step, &[old, one]);
                self.store(&p, new);
                if *prefix {
                    new
                } else {
                    old
                }
            }
        })
    }
}

#[cfg(all(test, debug_assertions))]
#[test]
fn seeded_primitive_computed_keys_need_no_helper_call() {
    use exact_js_vm::Realm;
    use exact_js_vm_api::*;
    struct Quiet;
    impl Host for Quiet {
        fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
            unreachable!()
        }
        fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> std::result::Result<HostValue, String> {
            unreachable!()
        }
    }
    let source = "const a = [0]; export function main(n) {
        let sum = 0; for (let i = 0; i < n; i++) {
            const key = i & 0; a[key] = 1; sum += a[key];
        } return sum;
    }";
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    for eager in [false, true] {
        let mut compiler = Compiler::new(&module);
        compiler.eager_key_conversion = eager;
        let artifact = compiler.module().unwrap();
        let mut realm = Realm::new(Default::default(), Default::default());
        realm
            .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
            .unwrap();
        for n in [64, 512] {
            let run = |r: &mut Realm| {
                r.start_call(
                    "main",
                    &[Value::Number(n as f64)],
                    &[Shape::Number],
                    &Shape::Number,
                    &mut Quiet,
                )
            };
            let expected = CallOutcome::Settled(Ok(Value::Number(n as f64)));
            assert_eq!(run(&mut realm), expected);
            realm.reset_counts();
            let start = std::time::Instant::now();
            assert_eq!(run(&mut realm), expected);
            let calls = realm.counts().ops[Op::CoreGlobal as usize].get();
            eprintln!(
                "eager={eager} {n}: {calls} helper instructions in {:?}",
                start.elapsed()
            );
            assert_eq!(calls, if eager { n } else { 0 });
        }
    }
}
