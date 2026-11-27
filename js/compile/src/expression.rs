use super::*;
enum Place {
    Binding(Id),
    Named(Reg, String),
    Index(Reg, Reg),
    Private(Reg, Reg),
}
impl<'a> Compiler<'a> {
    fn place(&mut self, x: &'a Expr) -> Result<Place> {
        match &x.kind {
            ExprKind::Local(i) => Ok(Place::Binding(*i)),
            ExprKind::Member(obj, k) => {
                let obj = self.expr(obj)?;
                Ok(match k {
                    Key::Named(n) => Place::Named(obj, n.clone()),
                    Key::Computed(k) => Place::Index(obj, self.expr(k)?),
                    Key::Private(id) => Place::Private(obj, self.read(*id)),
                })
            }
            _ => self.err(x.span, "Expected a writable reference"),
        }
    }
    fn assignment_place(&mut self, x: &'a Expr) -> Result<Place> {
        Ok(match self.place(x)? {
            Place::Index(object, key) => {
                Place::Index(object, self.internal(b"\0propertyKey", &[key]))
            }
            place => place,
        })
    }
    pub(super) fn assign_existing(&mut self, reference: &'a Expr, value: Reg) -> Result<()> {
        let place = self.assignment_place(reference)?;
        self.store(&place, value);
        Ok(())
    }
    fn read_place(&mut self, p: &Place) -> Reg {
        match p {
            Place::Binding(id) => self.read(*id),
            Place::Named(o, k) => self.get(*o, k),
            Place::Index(o, k) => self.value(Op::GetElem, &[*o, *k]),
            Place::Private(o, k) => self.internal(b"\0privateGet", &[*o, *k]),
        }
    }
    fn store(&mut self, p: &Place, v: Reg) {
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
            Place::Named(o, k) => self.set(*o, k, v),
            Place::Index(o, k) => self.emit(Op::SetElem, &[*o, *k, v]),
            Place::Private(o, k) => {
                self.internal(b"\0privateSet", &[*o, *k, v]);
            }
        }
    }
    fn binary(&mut self, op: &str, a: Reg, b: Reg, span: Span) -> Result<Reg> {
        use Op::*;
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
    fn construct(&mut self, target: Reg, new_target: Reg, args: &'a [Expr]) -> Result<Reg> {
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
        let proto = self.internal(b"\0superBase", &[class]);
        let receiver = self.expr(receiver)?;
        let key = match key {
            Key::Named(n) => self.text(n.as_bytes()),
            Key::Computed(k) => self.expr(k)?,
            Key::Private(_) => unreachable!("private super member"),
        };
        Ok((self.value(Op::GetSuper, &[proto, key, receiver]), receiver))
    }
    fn call(&mut self, callee: &'a Expr, args: &'a [Expr], new: bool) -> Result<Reg> {
        let (target, receiver) = if let ExprKind::SuperMember(base, receiver, key) = &callee.kind {
            self.super_member(base, receiver, key)?
        } else if let ExprKind::Member(..) = &callee.kind {
            let place = self.place(callee)?;
            let receiver = match place {
                Place::Named(r, _) | Place::Index(r, _) | Place::Private(r, _) => r,
                _ => unreachable!(),
            };
            (self.read_place(&place), receiver)
        } else {
            (self.expr(callee)?, self.value(Op::LoadUndef, &[]))
        };
        if new {
            self.construct(target, target, args)
        } else {
            let (base, n) = self.arguments(&[], args)?;
            Ok(self.value(Op::CallMethod, &[target, receiver, base, n]))
        }
    }
    pub(super) fn property_name(&mut self, key: &'a Key) -> Result<Reg> {
        match key {
            Key::Named(name) => Ok(self.text(name.as_bytes())),
            Key::Computed(key) => {
                let key = self.expr(key)?;
                Ok(self.internal(b"\0propertyKey", &[key]))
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
        self.internal(b"\0accessor", &[obj, key, f, getter, enumerable]);
    }
    pub(super) fn expr(&mut self, x: &'a Expr) -> Result<Reg> {
        Ok(match &x.kind {
            ExprKind::Number(n) => self.number(*n),
            ExprKind::String(b) => self.text(b),
            ExprKind::Bool(b) => self.value(Op::LoadBool, &[*b as u32]),
            ExprKind::Null => self.value(Op::LoadNull, &[]),
            ExprKind::Undefined => self.value(Op::LoadUndef, &[]),
            ExprKind::Local(id) => self.read(*id),
            ExprKind::Global(n) => self.global(n, false),
            ExprKind::Function(f) => self.closure(f)?,
            ExprKind::Object(fields) => {
                let shape = self.shape(fields.iter().filter_map(|(k, _, _)| match k {
                    Key::Named(n) => Some(n.as_str()),
                    _ => None,
                }));
                let obj = self.value(Op::NewObject, &[shape]);
                let has_accessors = fields.iter().any(|(_, _, accessor)| accessor.is_some());
                for (key, x, accessor) in fields {
                    if let Some(getter) = accessor {
                        let key = self.property_name(key)?;
                        let f = self.expr(x)?;
                        self.define_accessor(obj, key, f, *getter, true);
                        continue;
                    }
                    if has_accessors {
                        let key = self.property_name(key)?;
                        let value = self.expr(x)?;
                        let enumerable = self.value(Op::LoadBool, &[1]);
                        self.internal(b"\0method", &[obj, key, value, enumerable]);
                        continue;
                    }
                    match key {
                        Key::Named(n) => {
                            let val = self.expr(x)?;
                            self.set(obj, n, val)
                        }
                        Key::Private(_) => unreachable!("private object key"),
                        Key::Computed(key) => {
                            let key = self.expr(key)?;
                            let key = self.internal(b"\0propertyKey", &[key]);
                            let val = self.expr(x)?;
                            self.emit(Op::SetElem, &[obj, key, val]);
                        }
                    }
                }
                obj
            }
            ExprKind::Array(xs) => {
                let arr = self.value(Op::NewArray, &[]);
                for x in xs {
                    if let Some(x) = x {
                        let v = self.expr(x)?;
                        self.emit(Op::ArrayPush, &[arr, v])
                    } else {
                        self.emit(Op::ArrayHole, &[arr])
                    }
                }
                arr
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
            ExprKind::Member(..) => {
                let p = self.place(x)?;
                self.read_place(&p)
            }
            ExprKind::Call(c, args, new) => self.call(c, args, *new)?,
            ExprKind::SuperMember(base, receiver, key) => self.super_member(base, receiver, key)?.0,
            ExprKind::SuperCall {
                parent,
                receiver,
                new_target,
                class,
                args,
            } => {
                let target = self.read(*parent);
                let new_target = self.read(*new_target);
                let obj = self.construct(target, new_target, args)?;
                let prior = self.raw_read(*receiver);
                self.internal(b"\0bindDerivedThis", &[prior]);
                self.write(*receiver, obj);
                let class = self.read(*class);
                self.internal(b"\0initializeInstance", &[class, obj]);
                obj
            }
            ExprKind::CheckedThis(id) => {
                let object = self.raw_read(*id);
                self.internal(b"\0checkedThis", &[object])
            }
            ExprKind::PrivateIn(id, object) => {
                let key = self.read(*id);
                let object = self.expr(object)?;
                self.internal(b"\0privateHas", &[object, key])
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
            ExprKind::Unary(op, arg) if op == "delete" => {
                if matches!(&arg.kind, ExprKind::Member(..)) {
                    match self.place(arg)? {
                        Place::Named(obj, n) => {
                            let k = self.string(n.as_bytes());
                            self.value(Op::DeleteProp, &[obj, k])
                        }
                        Place::Index(obj, key) => self.value(Op::DeleteElem, &[obj, key]),
                        _ => unreachable!(),
                    }
                } else {
                    self.expr(arg)?;
                    self.value(Op::LoadBool, &[1])
                }
            }
            ExprKind::Unary(op, arg) => {
                let r = match (&arg.kind, op.as_str()) {
                    (ExprKind::Global(n), "typeof") => self.global(n, true),
                    _ => self.expr(arg)?,
                };
                match op.as_str() {
                    "!" => self.value(Op::Not, &[r]),
                    "-" => self.value(Op::Neg, &[r]),
                    "+" => self.value(Op::ToNumber, &[r]),
                    "~" => {
                        let mask = self.number(-1.);
                        self.value(Op::BitXor, &[r, mask])
                    }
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
                let old = self.value(Op::ToNumber, &[old]);
                let one = self.number(1.);
                let new = self.value(if op == "++" { Op::Add } else { Op::Sub }, &[old, one]);
                self.store(&p, new);
                if *prefix { new } else { old }
            }
        })
    }
}
