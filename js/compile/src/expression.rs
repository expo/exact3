use super::*;
enum Place {
    Binding(Id),
    Named(Reg, String),
    Index(Reg, Reg),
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
                })
            }
            _ => self.err(x.span, "Expected a writable reference"),
        }
    }
    fn read_place(&mut self, p: &Place) -> Reg {
        match p {
            Place::Binding(id) => self.read(*id),
            Place::Named(o, k) => self.get(*o, k),
            Place::Index(o, k) => self.value(Op::GetElem, &[*o, *k]),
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
    fn arguments(&mut self, args: &'a [Expr]) -> Result<(Reg, u32)> {
        let n = args.len() as u32;
        let base = self.regs(n);
        for (i, x) in args.iter().enumerate() {
            let r = self.expr(x)?;
            self.emit(Op::Move, &[base + i as u32, r]);
        }
        Ok((base, n))
    }
    fn invoke_constructor(&mut self, cls: Reg, obj: Reg, base: Reg, n: u32) -> Reg {
        let ctor = self.value(Op::Constructor, &[cls]);
        let result = self.value(Op::Move, &[obj]);
        let skip = self.jump(Op::JumpIfFalse, &[ctor]);
        let val = self.value(Op::CallMethod, &[ctor, obj, base, n]);
        self.emit(Op::ConstructorResult, &[result, val, obj]);
        self.here(skip);
        result
    }
    fn super_member(
        &mut self,
        base: &'a Expr,
        receiver: &'a Expr,
        key: &'a Key,
    ) -> Result<(Reg, Reg)> {
        let class = self.expr(base)?;
        let proto = self.get(class, "prototype");
        let receiver = self.expr(receiver)?;
        let key = match key {
            Key::Named(n) => self.text(n.as_bytes()),
            Key::Computed(k) => self.expr(k)?,
        };
        Ok((self.value(Op::GetSuper, &[proto, key, receiver]), receiver))
    }
    fn call(&mut self, callee: &'a Expr, args: &'a [Expr], new: bool) -> Result<Reg> {
        if let ExprKind::Global(name) = &callee.kind {
            match name.as_str() {
                "Boolean" | "String" | "Number" if !new => {
                    let (base, n) = self.arguments(args)?;
                    let arg = if n > 0 {
                        base
                    } else {
                        self.value(Op::LoadUndef, &[])
                    };
                    return Ok(match name.as_str() {
                        "Boolean" => {
                            let v = self.value(Op::Not, &[arg]);
                            self.value(Op::Not, &[v])
                        }
                        "String" => {
                            let s = self.text(b"");
                            if n == 0 {
                                s
                            } else {
                                self.value(Op::StrConcat, &[s, arg])
                            }
                        }
                        _ => {
                            if n == 0 {
                                self.number(0.)
                            } else {
                                self.value(Op::ToNumber, &[arg])
                            }
                        }
                    });
                }
                "ArrayBuffer" | "Uint8Array" if new => {
                    let (base, n) = self.arguments(args)?;
                    let len = if n > 0 { base } else { self.number(0.) };
                    let buf = self.value(Op::NewArrayBuffer, &[len]);
                    return Ok(if name == "ArrayBuffer" {
                        buf
                    } else {
                        self.value(Op::NewUint8Array, &[buf])
                    });
                }
                "Error" | "TypeError" | "RangeError" | "EvalError" | "ReferenceError" => {
                    let (base, n) = self.arguments(args)?;
                    let e = self.error(name, "");
                    if n > 0 {
                        let s = self.text(b"");
                        let msg = self.value(Op::StrConcat, &[s, base]);
                        self.set(e, "message", msg);
                    }
                    return Ok(e);
                }
                _ => {}
            }
        }
        if let ExprKind::Member(obj, Key::Named(k)) = &callee.kind {
            if matches!(&obj.kind,ExprKind::Global(g) if g=="Symbol") && k == "for" && !new {
                let (base, n) = self.arguments(args)?;
                let key = if n == 0 {
                    self.value(Op::LoadUndef, &[])
                } else {
                    base
                };
                let s = self.text(b"");
                let key = self.value(Op::StrConcat, &[s, key]);
                let map = self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY]);
                return Ok(self.value(Op::RegistrySymbol, &[map, key]));
            }
        }
        let (target, receiver) = if let ExprKind::SuperMember(base, receiver, key) = &callee.kind {
            self.super_member(base, receiver, key)?
        } else if let ExprKind::Member(..) = &callee.kind {
            let place = self.place(callee)?;
            let receiver = match place {
                Place::Named(r, _) | Place::Index(r, _) => r,
                _ => unreachable!(),
            };
            (self.read_place(&place), receiver)
        } else {
            (self.expr(callee)?, self.value(Op::LoadUndef, &[]))
        };
        let (base, n) = self.arguments(args)?;
        Ok(if new {
            let obj = self.value(Op::NewInstance, &[target]);
            self.invoke_constructor(target, obj, base, n)
        } else {
            self.value(Op::CallMethod, &[target, receiver, base, n])
        })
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
                let shape = self.shape(fields.iter().filter_map(|(k, _)| match k {
                    Key::Named(n) => Some(n.as_str()),
                    _ => None,
                }));
                let obj = self.value(Op::NewObject, &[shape]);
                for (k, x) in fields {
                    match k {
                        Key::Named(n) => {
                            let val = self.expr(x)?;
                            self.set(obj, n, val)
                        }
                        Key::Computed(key) => {
                            let key = self.expr(key)?;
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
                    let v = self.expr(x)?;
                    self.emit(Op::ArrayPush, &[arr, v]);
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
            ExprKind::Member(obj, Key::Named(key)) if matches!(&obj.kind,ExprKind::Global(n) if n=="Symbol") =>
            {
                let registry = self.value(Op::LoadGlobal, &[WELL_KNOWN]);
                let s = self.text(key.as_bytes());
                self.value(Op::RegistrySymbol, &[registry, s])
            }
            ExprKind::Member(..) => {
                let p = self.place(x)?;
                self.read_place(&p)
            }
            ExprKind::Call(c, args, new) => self.call(c, args, *new)?,
            ExprKind::SuperMember(base, receiver, key) => self.super_member(base, receiver, key)?.0,
            ExprKind::SuperCall(cls, recv, args) => {
                let cls = self.expr(cls)?;
                let obj = self.expr(recv)?;
                let (base, n) = self.arguments(args)?;
                self.invoke_constructor(cls, obj, base, n)
            }
            ExprKind::Class(methods, parent) => {
                let parent = if let Some((id, x)) = parent {
                    let r = self.expr(x)?;
                    self.write(*id, r);
                    r
                } else {
                    self.value(Op::LoadNull, &[])
                };
                let ctor = if let Some(m) = methods.iter().find(|m| m.kind == "constructor") {
                    self.closure(&m.function)?
                } else {
                    self.value(Op::LoadUndef, &[])
                };
                let cls = self.value(Op::NewClass, &[ctor, parent]);
                let proto = self.get(cls, "prototype");
                for m in methods.iter().filter(|m| m.kind != "constructor") {
                    let f = self.closure(&m.function)?;
                    let v = if m.kind == "get" {
                        self.value(Op::Getter, &[f])
                    } else {
                        f
                    };
                    self.set(proto, &m.name, v)
                }
                cls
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
                let p = self.place(lhs)?;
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
                let p = self.place(x)?;
                let old = self.read_place(&p);
                let old = self.value(Op::ToNumber, &[old]);
                let one = self.number(1.);
                let new = self.value(if op == "++" { Op::Add } else { Op::Sub }, &[old, one]);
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
