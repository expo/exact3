use super::*;
pub(super) enum Place {
    Binding(Id),
    Global(Reg, String),
    Named(Reg, String),
    Index(Reg, Reg),
    Private(Reg, Reg),
}
impl<'a> Compiler<'a> {
    /// The reference `x` names. `pure` says that nothing evaluated while the
    /// place is held can write a local, so its object and key may be the
    /// locals' own registers.
    fn place(&mut self, x: &'a Expr, pure: bool) -> Result<Place> {
        match &x.kind {
            ExprKind::Local(i) => Ok(Place::Binding(*i)),
            ExprKind::Global(n) => {
                let object = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                Ok(Place::Global(object, n.clone()))
            }
            ExprKind::Member(obj, k) => {
                let key_pure = match k {
                    Key::Computed(key) => Self::writes_nothing(key),
                    _ => true,
                };
                let obj = if pure && key_pure {
                    self.operand(obj)?
                } else {
                    self.expr(obj)?
                };
                self.member_place(obj, k, pure)
            }
            _ => self.err(x.span, "Expected a writable reference"),
        }
    }
    fn member_place(&mut self, object: Reg, key: &'a Key, pure: bool) -> Result<Place> {
        Ok(match key {
            Key::Named(name) => Place::Named(object, name.clone()),
            Key::Computed(key) if pure => Place::Index(object, self.operand(key)?),
            Key::Computed(key) => Place::Index(object, self.expr(key)?),
            Key::Private(id) => Place::Private(object, self.read(*id)),
        })
    }
    pub(super) fn assignment_place(&mut self, x: &'a Expr, pure: bool) -> Result<Place> {
        let literal = matches!(&x.kind, ExprKind::Member(_, Key::Computed(key))
            if matches!(key.kind, ExprKind::Number(_) | ExprKind::String(_)));
        Ok(match self.place(x, pure)? {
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
        let place = self.assignment_place(reference, true)?;
        self.store(&place, value);
        Ok(())
    }
    fn read_place(&mut self, p: &Place) -> Reg {
        match p {
            Place::Binding(id) => self.read(*id),
            Place::Global(_, name) => self.global(name, false),
            Place::Named(o, k) => self.get(*o, k),
            Place::Index(o, k) => self.value(Op::GetElem, &[*o, *k]),
            Place::Private(o, k) => {
                if self.helpers {
                    self.call_core(b"\0privateGet", &[*o, *k])
                } else {
                    self.value(Op::PrivateGet, &[*o, *k])
                }
            }
        }
    }
    pub(super) fn store(&mut self, p: &Place, v: Reg) {
        match p {
            Place::Binding(id) if self.m.symbols[*id].immutable => {
                let err = self.error("TypeError", "Assignment to a constant binding");
                self.emit(Op::Throw, &[err])
            }
            Place::Binding(id) => {
                if self.m.symbols[*id].lexical && !self.proven(*id) {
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
                if self.helpers {
                    self.call_core(b"\0privateSet", &[*o, *k, v]);
                } else {
                    self.emit(Op::PrivateSet, &[*o, *k, v]);
                }
            }
        }
    }
    pub(super) fn binary(&mut self, op: &str, a: Reg, b: Reg, span: Span) -> Result<Reg> {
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
            // A literal in an outgoing window costs one word in its final
            // slot. Borrowing an invariant register here could force the
            // callee to copy the receiver and its arguments on entry.
            let r = match x.kind {
                ExprKind::Number(n) if self.cached_number(n.to_bits()).is_some() => self.number(n),
                _ => self.operand(x)?,
            };
            self.into(r, base + (prefix.len() + i) as u32);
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
            let value = self.operand(element)?;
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
        if !self.helpers {
            let (base, n) = self.arguments(&[], args)?;
            return Ok(self.value(Op::Construct, &[target, new_target, base, n]));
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
    fn call_target(&mut self, callee: &'a Expr, args: &'a [Expr]) -> Result<(Reg, Reg)> {
        if let ExprKind::Chain(expression) = &callee.kind {
            return self.chain(expression, false);
        }
        if let ExprKind::SuperMember(base, receiver, key) = &callee.kind {
            return self.super_member(base, receiver, key);
        }
        if let ExprKind::Member(..) = &callee.kind {
            let pure = args.iter().all(Self::writes_nothing);
            let place = self.place(callee, pure)?;
            let receiver = match place {
                Place::Named(r, _) | Place::Index(r, _) | Place::Private(r, _) => r,
                _ => unreachable!(),
            };
            Ok((self.read_place(&place), receiver))
        } else {
            let pure = args.iter().all(Self::writes_nothing);
            let target = if pure {
                self.operand(callee)?
            } else {
                self.expr(callee)?
            };
            Ok((target, self.value(Op::LoadUndef, &[])))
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
            // The receiver and the arguments are consecutive registers above
            // every live one, so the callee's window can begin at the
            // receiver (LLP 1189 §12.3, frames).
            let window = self.reg();
            self.into(receiver, window);
            let (base, n) = self.arguments(prefix, args)?;
            debug_assert_eq!(base, window + 1);
            // The arguments' temporaries are dead once the call is made.
            if !self.seeded(|s| s.copy_operands) {
                self.frame().next = window;
            }
            Ok(self.value(Op::CallMethod, &[target, window, base, n]))
        }
    }

    fn is_stack_closure_candidate(fun: &Function) -> bool {
        !fun.constructable
            && !fun.asynchronous
            && !fun.generator
            && fun.name.is_none()
            && fun.receiver.is_none()
            && fun.arguments.is_none()
            && fun.new_target.is_none()
            && fun.rest.is_none()
    }

    fn call(&mut self, callee: &'a Expr, args: &'a [Expr], new: bool) -> Result<Reg> {
        let (target, receiver) = self.call_target(callee, args)?;
        if new {
            return self.construct(target, target, args);
        }
        if !self.helpers && !self.seeded(|s| s.function_helper) {
            if let Some((first, trailing)) = args.split_first() {
                if let ExprKind::Function(fun) = &first.kind {
                    let local_or_empty = matches!(
                        trailing,
                        [] | [Expr {
                            kind: ExprKind::Local(_),
                            ..
                        }]
                    );
                    if local_or_empty && Self::is_stack_closure_candidate(fun) {
                        let length = fun
                            .params
                            .iter()
                            .take_while(|p| !matches!(p.kind, PatternKind::Default(..)))
                            .count();
                        if length <= i32::MAX as usize {
                            return self.call_with_thunk(
                                target,
                                receiver,
                                fun,
                                length as u32,
                                trailing.first(),
                            );
                        }
                    }
                }
            }
        }
        self.call_value(target, receiver, &[], args)
    }

    fn call_with_thunk(
        &mut self,
        target: Reg,
        receiver: Reg,
        fun: &'a Function,
        length: u32,
        trailing: Option<&'a Expr>,
    ) -> Result<Reg> {
        let (func_idx, free) = self.compile_closure_body(fun)?;
        let captures = free.len() as u32;
        let cap_base = self.regs(captures + 2);
        for (i, id) in free.iter().enumerate() {
            let r = self.cell(*id);
            self.into(r, cap_base + i as u32);
        }
        let out = self.reg();
        let fast = self.value(Op::IsForwardingThunk, &[target]);
        let argc = 1 + u32::from(trailing.is_some());
        let window = self.regs(argc + 1);
        let skip_function = self.jump(Op::JumpIfTrue, &[fast]);
        let name = self.text(fun.display_name.as_bytes());
        self.into(name, cap_base + captures);
        let source = self.text(fun.source.as_bytes());
        self.into(source, cap_base + captures + 1);
        let flags = (length << 1) | u32::from(fun.constructable);
        self.emit(
            Op::NewFunction,
            &[window + 1, func_idx, cap_base, captures + 2, flags],
        );
        self.here(skip_function);
        if let Some(local) = trailing {
            // A local can still be in its dead zone. Evaluate it once on either path.
            let argument = self.operand(local)?;
            self.into(argument, window + 2);
        }
        let call_stack = self.jump(Op::JumpIfTrue, &[fast]);
        self.into(receiver, window);
        self.emit(Op::CallMethod, &[out, target, window, window + 1, argc]);
        let done = self.jump(Op::Jump, &[]);
        self.here(call_stack);
        self.emit(
            Op::CallStackClosure,
            &[out, target, func_idx, cap_base, captures],
        );
        self.here(done);
        Ok(out)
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
                let place = self.member_place(object, key, false)?;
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
    /// A literal whose load costs one unit whatever its value. A string
    /// literal's load is charged by its bytes, so it stays where the
    /// literal names it, after the spread before it.
    fn is_pure_literal(expr: &Expr) -> bool {
        matches!(
            expr.kind,
            ExprKind::Number(_) | ExprKind::Bool(_) | ExprKind::Null | ExprKind::Undefined
        )
    }

    /// How many of the properties after a leading spread its instruction
    /// takes: the first, if it is a named literal and a run of its own. The
    /// sequence the instruction replaces loads a property's value after the
    /// spread has run, so a spread that throws has paid for no value; one
    /// load before the instruction costs what the dispatch it saves does,
    /// and a second would be a unit that sequence never spends. It defines
    /// a longer run in one instruction, which gives the object of a spread
    /// of no field one record for the count of its names; taking the first
    /// of them would leave the others to be defined one at a time, so a
    /// longer run stays whole.
    fn pure_property_run(&self, fields: &'a [ObjectEntry]) -> usize {
        if self.helpers || self.seeded(|s| s.literal_helpers) {
            return 0;
        }
        match fields.first() {
            Some(ObjectEntry::Property(Key::Named(_), value, None))
                if Self::is_pure_literal(value)
                    && (self.property_run(fields) == 1 || self.seeded(|s| s.spread_splits)) =>
            {
                1
            }
            _ => 0,
        }
    }

    fn object_literal(&mut self, fields: &'a [ObjectEntry]) -> Result<Reg> {
        let dynamic = fields
            .iter()
            .any(|field| !matches!(field, ObjectEntry::Property(Key::Named(_), _, None)));
        let (object, mut rest) = if dynamic {
            if let Some(ObjectEntry::Spread(source)) = fields.first() {
                let run = self.pure_property_run(&fields[1..]);
                if run > 0 {
                    let source = self.expr(source)?;
                    let parts = fields[1..1 + run].iter().map(|field| match field {
                        ObjectEntry::Property(Key::Named(name), value, None) => {
                            (name.as_str(), value)
                        }
                        _ => unreachable!(),
                    });
                    let shape = self.shape(parts.clone().map(|(name, _)| name));
                    let window = self.regs(run as u32);
                    for (i, (_, value)) in parts.enumerate() {
                        let value = self.expr(value)?;
                        self.into(value, window + i as u32);
                    }
                    let object =
                        self.value(Op::ObjectFromSpread, &[source, shape, window, run as u32]);
                    (object, &fields[1 + run..])
                } else {
                    let shape = self.shape(std::iter::empty());
                    (self.value(Op::NewObject, &[shape]), fields)
                }
            } else {
                let shape = self.shape(std::iter::empty());
                (self.value(Op::NewObject, &[shape]), fields)
            }
        } else {
            let shape = self.shape(fields.iter().filter_map(|field| match field {
                ObjectEntry::Property(Key::Named(name), _, None) => Some(name.as_str()),
                _ => None,
            }));
            (self.value(Op::NewObject, &[shape]), fields)
        };
        let base = self.frame().next;
        while let Some(field) = rest.first() {
            self.frame().next = base;
            let run = if dynamic { self.property_run(rest) } else { 0 };
            if run > 0 {
                self.define_properties(object, &rest[..run])?;
                rest = &rest[run..];
                continue;
            }
            rest = &rest[1..];
            match field {
                ObjectEntry::Property(key, value, accessor) if dynamic => {
                    let infer_name = matches!(key, Key::Computed(_))
                        && matches!(&value.kind,
                        ExprKind::Function(function) if function.display_name.is_empty());
                    let key = if !self.helpers && !infer_name && accessor.is_none() {
                        match key {
                            Key::Named(name) => self.text(name.as_bytes()),
                            Key::Computed(key) => {
                                let k = self.expr(key)?;
                                self.property_key(k)
                            }
                            Key::Private(id) => self.read(*id),
                        }
                    } else {
                        self.property_name(key)?
                    };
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
                    } else if self.helpers || self.seeded(|s| s.literal_helpers) {
                        self.call_core(b"\0publicField", &[object, key, value]);
                    } else {
                        self.emit(Op::DefineField, &[object, key, value]);
                    }
                }
                ObjectEntry::Property(Key::Named(key), value, None) => {
                    let value = self.operand(value)?;
                    self.set(object, key, value);
                }
                ObjectEntry::Spread(source) => {
                    let source = self.expr(source)?;
                    if self.helpers || self.seeded(|s| s.literal_helpers) {
                        self.call_core(b"\0copyDataProperties", &[object, source]);
                    } else {
                        self.emit(Op::SpreadObject, &[object, source]);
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
    /// How many entries from the first of `fields` are one run of named data
    /// properties with distinct names (LLP 1189 §12.5), at most the 64 a
    /// shape names. No program holds a literal's object before the literal
    /// is complete, so none can tell whether a property was defined before
    /// or after a later value was evaluated: one instruction defines the
    /// run once its values are evaluated, in order.
    fn property_run(&self, fields: &'a [ObjectEntry]) -> usize {
        if self.helpers || self.seeded(|s| s.literal_helpers) {
            return 0;
        }
        let mut names: Vec<&str> = vec![];
        for field in fields.iter().take(64) {
            match field {
                ObjectEntry::Property(Key::Named(name), _, None)
                    if !names.contains(&name.as_str()) =>
                {
                    names.push(name)
                }
                _ => break,
            }
        }
        names.len()
    }

    /// Defines on `object` the run of properties `fields`, which
    /// `property_run` measured.
    fn define_properties(&mut self, object: Reg, fields: &'a [ObjectEntry]) -> Result<()> {
        let parts = fields.iter().map(|field| match field {
            ObjectEntry::Property(Key::Named(name), value, None) => (name.as_str(), value),
            _ => unreachable!("a run holds named data properties"),
        });
        let shape = self.shape(parts.clone().map(|(name, _)| name));
        let window = self.regs(fields.len() as u32);
        for (i, (_, value)) in parts.enumerate() {
            let value = self.expr(value)?;
            self.into(value, window + i as u32);
        }
        self.emit(
            Op::DefineFields,
            &[object, shape, window, fields.len() as u32],
        );
        Ok(())
    }

    pub(super) fn expr(&mut self, x: &'a Expr) -> Result<Reg> {
        let previous = self.position.replace(x.span);
        let result = self.expression(x);
        self.position = previous;
        result
    }
    fn expression(&mut self, x: &'a Expr) -> Result<Reg> {
        Ok(match &x.kind {
            ExprKind::Number(n) => match self.cached_number(n.to_bits()) {
                Some(r) => self.value(Op::Move, &[r]),
                None => self.number(*n),
            },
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
                let (tag, receiver) = self.call_target(tag, values)?;
                let strings = self.template_strings(parts);
                self.call_value(tag, receiver, &[strings], values)?
            }
            ExprKind::Template(parts) => {
                let mut parts = parts.iter();
                let mut val = self.expr(parts.next().unwrap())?;
                for part in parts {
                    let r = self.operand(part)?;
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
                (ExprKind::Local(id), Key::Named(name))
                    if name == "length" && self.frame().lazy_arrays.contains(id) =>
                {
                    let r = self.raw_read(*id);
                    self.check(*id, r);
                    self.value(Op::LazyArrayLen, &[r])
                }
                _ => {
                    let p = self.place(x, true)?;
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
                if self.helpers {
                    self.call_core(b"\0privateHas", &[object, key])
                } else {
                    self.value(Op::PrivateHas, &[object, key])
                }
            }
            ExprKind::DefineField(object, key, value) => {
                let object = self.expr(object)?;
                let name = if !self.helpers {
                    match key {
                        Key::Named(name) => self.text(name.as_bytes()),
                        Key::Computed(key) => {
                            let k = self.expr(key)?;
                            self.property_key(k)
                        }
                        Key::Private(id) => self.read(*id),
                    }
                } else {
                    self.property_name(key)?
                };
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
                let alt = self.false_exits(c)?;
                let r = self.reg();
                let a = self.operand(a)?;
                self.into(a, r);
                let end = self.jump(Op::Jump, &[]);
                self.resolve_exits(alt);
                let b = self.operand(b)?;
                self.into(b, r);
                self.here(end);
                r
            }
            ExprKind::Sequence(xs) => {
                let (last, init) = xs.split_last().unwrap();
                for x in init {
                    self.effect(x)?
                }
                self.expr(last)?
            }
            ExprKind::Unary(op, arg) if op == "delete" => match &arg.kind {
                ExprKind::Member(..) => {
                    let place = self.place(arg, true)?;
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
                    _ => self.operand(arg)?,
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
            ExprKind::Binary(op, a, b) if matches!(op.as_str(), "&&" | "||" | "??") => {
                let a = self.expr(a)?;
                let skip = self.short(op, a).unwrap();
                let b = self.operand(b)?;
                self.emit(Op::Move, &[a, b]);
                self.here(skip);
                a
            }
            ExprKind::Binary(op, a, b) => {
                let mark = self.frame().next;
                let a = self.held(a, &[b])?;
                let b = self.operand(b)?;
                // The operands' temporaries are dead once the operator reads
                // them, in its one instruction (`**` is a call, whose callee
                // register must not take an operand's place).
                if op != "**" && !self.seeded(|s| s.copy_operands) {
                    self.frame().next = mark;
                }
                self.binary(op, a, b, x.span)?
            }
            ExprKind::Destructure(pattern, rhs) => {
                let value = self.expr(rhs)?;
                self.bind(pattern, value)?;
                value
            }
            ExprKind::Assign(op, lhs, rhs) => {
                let p = self.assignment_place(lhs, Self::writes_nothing(rhs))?;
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
            ExprKind::Update(op, x, prefix) => self.update(op, x, *prefix)?,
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

impl<'a> Compiler<'a> {
    /// An update expression. ToNumeric keeps a BigInt and the step is taken
    /// in the operand's type (ECMA-262 13.4.2.1); `Increment` and `Decrement`
    /// convert their operand once themselves, so only a postfix form, whose
    /// value is the converted operand, converts it separately.
    pub(super) fn update(&mut self, op: &str, x: &'a Expr, prefix: bool) -> Result<Reg> {
        let step = if op == "++" {
            Op::Increment
        } else {
            Op::Decrement
        };
        let p = self.assignment_place(x, true)?;
        if self.seeded(|s| s.update_temporaries) {
            let old = self.read_place(&p);
            let old = self.value(Op::ToNumeric, &[old]);
            let one = self.number_operand(1.);
            let new = self.value(step, &[old, one]);
            self.store(&p, new);
            return Ok(if prefix { new } else { old });
        }
        if let Place::Binding(id) = p {
            if !self.m.symbols[id].immutable {
                if let Some(r) = self.direct(id) {
                    let one = self.number_operand(1.);
                    return Ok(if prefix {
                        let new = self.value(step, &[r, one]);
                        self.emit(Op::Move, &[r, new]);
                        new
                    } else {
                        let old = self.value(Op::ToNumeric, &[r]);
                        self.emit(step, &[r, old, one]);
                        old
                    });
                }
            }
        }
        let old = self.read_place(&p);
        let old = if prefix {
            old
        } else {
            self.value(Op::ToNumeric, &[old])
        };
        let one = self.number_operand(1.);
        let new = self.value(step, &[old, one]);
        self.store(&p, new);
        Ok(if prefix { new } else { old })
    }
}
